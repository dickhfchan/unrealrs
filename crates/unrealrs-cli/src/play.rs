//! `unrealrs play`: runs a scene in real time and serves it to a browser.
//!
//! A `std::net` HTTP/1.1 server on 127.0.0.1, one thread per connection:
//!
//! - `GET /` the page (`play.html`, no external scripts): a canvas renderer
//!   of the player's view, keyboard and mouse input, and the HUD text.
//! - `GET /stream` server-sent events, one `data:` line of JSON per new frame
//!   (frame number, time, view, HUD, the shapes in world space, the latest
//!   log lines, the widgets, the last second's sounds and the version of the
//!   sound definitions).
//! - `GET /frame` the latest frame's JSON, for polling.
//! - `POST /input` lines of `press <Key> [x [y [z]]]`, `release <Key>`,
//!   `releaseall` and `mouse <dx> <dy>` for the first player controller,
//!   and `click <Widget>` for a button widget.
//! - `POST /exec` scene-script commands (no file access), answered with
//!   their output, as the MCP server's `exec`.
//! - `GET /audio?s=<Sound>` a file sound's audio bytes.
//! - `GET /image?i=<Image>` an image's bytes, for image widgets.
//! - `GET /model?f=<file>` a model a frame's shape names by `"m"`, as
//!   `unrealrs_engine::model::Model::to_json` gives it: frames name models,
//!   so the page fetches each one once.
//! - `GET /sounds` the sounds a frame's `"sfx"` may name, as tones for the
//!   page to synthesise (see `unrealrs_engine::presentation`).
//! - `GET /screenshot.png?w=<px>&h=<px>` the player's view as a PNG, drawn as
//!   the page draws it (`unrealrs_engine::render`), as the MCP server's
//!   `screenshot`.
//!
//! The world advances on the main thread with a `FixedStepClock` (1/60 s
//! steps, at most 5 per wake-up), so it plays in real time and stays
//! deterministic step by step; input and script commands reach it over a
//! channel and run between steps.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use unrealrs_core::{json_str, Vector};
use unrealrs_engine::camera::draw_list_json;
use unrealrs_engine::script::Session;
use unrealrs_engine::{FixedStepClock, PlayerController, World};

const PAGE: &str = include_str!("play.html");
/// The longest request head and body accepted.
const MAX_HEAD: usize = 16 * 1024;
const MAX_BODY: usize = 64 * 1024;
/// Connections served at once; more are turned away with 503.
const MAX_CONNECTIONS: usize = 64;
/// Log lines kept for the page.
const LOG_LINES: usize = 8;

/// The world and what the page is sent of it.
pub struct Game {
    pub session: Session,
    /// The latest frame message, and its frame number.
    frame_json: String,
    frame: u64,
    log: Vec<String>,
}

impl Game {
    /// Starts a game from a scene script, run as `unrealrs run` would (its
    /// `run` lines included), and begins play. The first player controller
    /// (a `player=true` pawn's, or the one a game mode logs in) gets the
    /// default input mappings unless the scene gave it some.
    /// Files the scene names (`mesh=`) are found in `base_dir`.
    #[cfg(test)]
    pub fn new(
        source: &str,
        make_world: fn() -> World,
        base_dir: Option<std::path::PathBuf>,
    ) -> Result<Self, String> {
        Self::with_access(source, make_world, base_dir, true)
    }

    /// [`Game::new`], reading files only if `allow_fs`.
    pub fn with_access(
        source: &str,
        make_world: fn() -> World,
        base_dir: Option<std::path::PathBuf>,
        allow_fs: bool,
    ) -> Result<Self, String> {
        let mut session = Session::new(make_world);
        // Save games go beside the scene, as Unreal's Saved/SaveGames.
        if allow_fs {
            session.world.save_dir = base_dir.as_ref().map(|d| d.join("Saved").join("SaveGames"));
        }
        session.base_dir = base_dir;
        session.allow_fs = allow_fs;
        let (output, error) = session.run_script(source);
        if let Some(e) = error {
            return Err(e);
        }
        session.allow_fs = false;
        // A game mode logs its player in as play begins: begin now (as the
        // first step would), so a scene whose player comes from its game mode
        // gets the default input too, not only one with a `player=true` pawn.
        session.world.begin_play();
        if let Some(&pc) = session.world.player_controllers().first() {
            let bare = session
                .world
                .behavior::<PlayerController>(pc)
                .is_some_and(|c| c.input.contexts.is_empty());
            if bare {
                unrealrs_engine::input::install_defaults(&mut session.world, pc);
            }
        }
        let mut game = Game {
            session,
            frame_json: String::new(),
            frame: u64::MAX,
            log: output.into_iter().rev().take(LOG_LINES).rev().collect(),
        };
        game.refresh();
        Ok(game)
    }

    /// Runs one fixed step.
    pub fn step(&mut self, dt: f64) {
        self.session.world.tick(dt);
        self.session.restart_if_asked();
        let lines = self.session.drain_events();
        self.log
            .extend(lines.into_iter().filter(|l| worth_showing(l)));
        let excess = self.log.len().saturating_sub(LOG_LINES);
        self.log.drain(..excess);
    }

    /// Rebuilds the frame message if the world has moved on.
    fn refresh(&mut self) {
        let world = &self.session.world;
        if world.frame() == self.frame {
            return;
        }
        self.frame = world.frame();
        let view = world.player_view().map_or_else(
            // No player: look at the origin from above and behind.
            || "{\"loc\":[-1200,0,700],\"rot\":[-30,0,0],\"fov\":90}".to_string(),
            |v| v.to_json(),
        );
        let log: Vec<String> = self.log.iter().map(|l| json_str(l)).collect();
        self.frame_json = format!(
            "{{\"frame\":{},\"time\":{},\"view\":{},\"hud\":{},\"shapes\":{},\"log\":[{}],\
             \"ui\":{},\"cursor\":{},\"fx\":{},\"sfx\":{},\"snd\":{},\"sv\":{}}}",
            world.frame(),
            unrealrs_core::num(world.time_seconds()),
            view,
            json_str(&world.hud),
            draw_list_json(world),
            log.join(","),
            world.presentation.widgets_json(),
            world.presentation.show_cursor,
            world.particles.json(),
            // The last second's sounds: a page skipping frames still hears
            // each once, by its "q".
            world
                .presentation
                .played_json(world.frame().saturating_sub(60)),
            world.presentation.active_json(),
            world.presentation.sounds_version
        );
    }

    /// Applies one line of page input to the first player controller.
    pub fn input(&mut self, line: &str) -> Result<(), String> {
        let world = &mut self.session.world;
        // `click <Widget>`: a button on the page was clicked.
        if let ["click", widget] = line.split_whitespace().collect::<Vec<_>>().as_slice() {
            if widget.len() > 64
                || !widget
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return Err(format!("bad widget name '{widget}'"));
            }
            return unrealrs_engine::blueprint::click_widget(world, widget);
        }
        let pc = *world
            .player_controllers()
            .first()
            .ok_or("no player controller")?;
        let controller = world
            .behavior_mut::<PlayerController>(pc)
            .ok_or("no player controller")?;
        let words: Vec<&str> = line.split_whitespace().collect();
        let number = |s: &str| {
            s.parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .ok_or_else(|| format!("bad number '{s}'"))
        };
        let key_ok = |k: &str| k.len() <= 32 && k.chars().all(|c| c.is_ascii_alphanumeric());
        match words.as_slice() {
            ["press", key, values @ ..] if key_ok(key) && values.len() <= 3 => {
                let mut v = [1.0, 0.0, 0.0];
                for (i, s) in values.iter().enumerate() {
                    v[i] = number(s)?;
                }
                controller.input.press(key, Vector::new(v[0], v[1], v[2]));
            }
            ["release", key] if key_ok(key) => controller.input.release(key),
            ["releaseall"] => controller.input.release_all(),
            ["mouse", dx, dy] => {
                let (dx, dy) = (number(dx)?, number(dy)?);
                controller.input.press("Mouse2D", Vector::new(dx, dy, 0.0));
            }
            [] => {}
            _ => return Err(format!("bad input line '{line}'")),
        }
        Ok(())
    }
}

/// What the connection threads see of the game: the latest frame message.
/// The world itself stays on the thread that steps it (it is not `Send`);
/// connections reach it through `Command`s.
struct Shared {
    published: Mutex<(u64, String)>,
    new_frame: Condvar,
    stop: AtomicBool,
}

impl Shared {
    fn new() -> Self {
        Shared {
            published: Mutex::new((u64::MAX, String::new())),
            new_frame: Condvar::new(),
            stop: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> MutexGuard<'_, (u64, String)> {
        // A panic while holding the lock leaves a whole message: go on with it.
        self.published.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn publish(&self, game: &Game) {
        let mut published = self.lock();
        if published.0 != game.frame {
            *published = (game.frame, game.frame_json.clone());
            self.new_frame.notify_all();
        }
    }
}

/// A request for the game thread.
enum Command {
    /// Lines of page input; the reply is the errors, if any.
    Input(String, Sender<Vec<String>>),
    /// Script lines; the reply is their output and whether they all ran.
    Exec(String, Sender<(bool, Vec<String>)>),
    /// A picture of the world, width by height; the reply is a PNG file.
    Screenshot(usize, usize, Sender<Vec<u8>>),
    /// The sound definitions' JSON.
    Sounds(Sender<String>),
    /// A model's JSON, if the world has loaded that file.
    Model(String, Sender<Option<String>>),
    /// A sound's audio file: its name and bytes, if it has one.
    Audio(String, Sender<Option<(String, std::sync::Arc<Vec<u8>>)>>),
    /// An image's file: its name and bytes, if the world has that image.
    Image(String, Sender<Option<(String, std::sync::Arc<Vec<u8>>)>>),
}

impl Game {
    fn run_command(&mut self, command: Command) {
        match command {
            Command::Input(body, reply) => {
                let errors = body
                    .lines()
                    .filter_map(|line| self.input(line.trim()).err())
                    .collect();
                let _ = reply.send(errors);
            }
            Command::Sounds(reply) => {
                let _ = reply.send(self.session.world.presentation.sounds_json());
            }
            Command::Image(image, reply) => {
                let _ = reply.send(self.session.world.presentation.image_file(&image));
            }
            Command::Audio(sound, reply) => {
                let _ = reply.send(self.session.world.presentation.audio_file(&sound));
            }
            Command::Model(file, reply) => {
                let _ = reply.send(self.session.world.models.get(&file).map(|m| m.to_json()));
            }
            Command::Screenshot(width, height, reply) => {
                use unrealrs_engine::render;
                let (image, _) = render::screenshot(&self.session.world, None, width, height);
                let _ = reply.send(render::encode_png(&image));
            }
            Command::Exec(body, reply) => {
                let mut out = Vec::new();
                let mut ok = true;
                for (index, line) in body.lines().enumerate() {
                    let result = self.session.exec_line(line);
                    out.extend(self.session.drain_events());
                    match result {
                        Ok(lines) => out.extend(lines),
                        Err(e) => {
                            out.push(format!("error: line {}: {e}", index + 1));
                            ok = false;
                            break;
                        }
                    }
                }
                self.log.extend(out.iter().cloned());
                let excess = self.log.len().saturating_sub(LOG_LINES);
                self.log.drain(..excess);
                self.refresh();
                let _ = reply.send((ok, out));
            }
        }
    }

    /// Runs the commands waiting, then the steps due, and publishes the frame.
    fn pump(&mut self, clock: &mut FixedStepClock, commands: &Receiver<Command>, shared: &Shared) {
        while let Ok(command) = commands.try_recv() {
            self.run_command(command);
        }
        for _ in 0..clock.accumulate_now() {
            self.step(clock.step());
        }
        self.refresh();
        shared.publish(self);
    }
}

/// `unrealrs play <scene> [--port N]`.
pub fn serve(path: &str, port: u16, make_world: fn() -> World) -> ExitCode {
    let source = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot read {path}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let base_dir = std::path::Path::new(path).parent().map(|d| d.to_path_buf());
    match start(&source, base_dir, true, port, make_world) {
        Ok(server) => {
            println!(
                "unrealrs play: {path} at http://{}/  (Ctrl-C to stop)",
                server.address
            );
            let _ = server.game.join();
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {path}: {e}");
            ExitCode::FAILURE
        }
    }
}

/// A play server running in the background.
pub struct Server {
    /// `127.0.0.1:<port>`.
    pub address: String,
    shared: Arc<Shared>,
    game: thread::JoinHandle<()>,
}

impl Server {
    /// Stops the game and closes the port.
    pub fn stop(self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        // Wake the listener so it sees the stop.
        let _ = TcpStream::connect(&self.address);
        let _ = self.game.join();
    }
}

/// Builds the game from a scene script and serves it on `port` (0 for any free
/// one), on threads of its own. Files the scene names are read from
/// `base_dir`, if `allow_fs`.
pub fn start(
    source: &str,
    base_dir: Option<std::path::PathBuf>,
    allow_fs: bool,
    port: u16,
    make_world: fn() -> World,
) -> Result<Server, String> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|e| format!("cannot listen on 127.0.0.1:{port}: {e}"))?;
    let address = listener
        .local_addr()
        .map_or(format!("127.0.0.1:{port}"), |a| a.to_string());
    let shared = Arc::new(Shared::new());
    let (sender, commands) = mpsc::channel();
    // A world stays on one thread: the game is built on the thread it plays on.
    let (built, ready) = mpsc::channel();
    let game_shared = Arc::clone(&shared);
    let source = source.to_string();
    let game = thread::spawn(move || {
        let shared = game_shared;
        let mut game = match Game::with_access(&source, make_world, base_dir, allow_fs) {
            Ok(g) => {
                let _ = built.send(Ok(()));
                g
            }
            Err(e) => {
                let _ = built.send(Err(e));
                return;
            }
        };
        let mut clock = FixedStepClock::new(1.0 / 60.0, 5);
        clock.accumulate_now();
        while !shared.stop.load(Ordering::SeqCst) {
            game.pump(&mut clock, &commands, &shared);
            let wait = clock.until_next_step();
            thread::sleep(wait.clamp(Duration::from_millis(1), Duration::from_millis(17)));
        }
    });
    if let Err(e) = ready
        .recv()
        .unwrap_or_else(|_| Err("the game stopped".into()))
    {
        let _ = game.join();
        return Err(e);
    }
    {
        let shared = Arc::clone(&shared);
        thread::spawn(move || accept(listener, &shared, &sender));
    }
    Ok(Server {
        address,
        shared,
        game,
    })
}

/// Serves each connection on its own thread.
fn accept(listener: TcpListener, shared: &Arc<Shared>, commands: &Sender<Command>) {
    let open = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        if shared.stop.load(Ordering::SeqCst) {
            return;
        }
        let Ok(mut stream) = stream else { continue };
        if open.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
            let _ = respond(
                &mut stream,
                "503 Service Unavailable",
                "text/plain",
                b"busy\n",
            );
            continue;
        }
        open.fetch_add(1, Ordering::SeqCst);
        let (shared, open, commands) = (Arc::clone(shared), Arc::clone(&open), commands.clone());
        thread::spawn(move || {
            let _ = handle(stream, &shared, &commands);
            open.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

/// Whether a log line is news to a player: not the collision, movement and
/// AI chatter every frame brings.
fn worth_showing(line: &str) -> bool {
    let message = line.split_once("] ").map_or(line, |(_, m)| m);
    let kind = message.split(' ').next().unwrap_or("");
    !matches!(
        kind,
        "Hit"
            | "BeginOverlap"
            | "EndOverlap"
            | "EndPlay"
            | "StartFalling"
            | "Landed"
            | "Jump"
            | "BTActive"
            | "ServiceTick"
            | "MoveRequest"
            | "MoveCompleted"
            | "TargetPerceptionUpdated"
            | "ElapsedTime"
    )
}

struct Request {
    method: String,
    path: String,
    body: Vec<u8>,
}

fn read_request(stream: &mut TcpStream) -> Result<Request, String> {
    let mut reader = BufReader::new(stream);
    let mut head = Vec::new();
    loop {
        let mut line = Vec::new();
        let n = reader
            .by_ref()
            .take((MAX_HEAD - head.len()) as u64 + 1)
            .read_until(b'\n', &mut line)
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("connection closed".into());
        }
        head.extend_from_slice(&line);
        if head.len() > MAX_HEAD {
            return Err("request head too large".into());
        }
        if line == b"\r\n" || line == b"\n" {
            break;
        }
    }
    let head = String::from_utf8_lossy(&head);
    let mut lines = head.lines();
    let mut first = lines.next().unwrap_or("").split_whitespace();
    let method = first.next().unwrap_or("").to_string();
    let path = first.next().unwrap_or("").to_string();
    let mut length = 0;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                length = value
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| "bad content-length")?;
            }
        }
    }
    if length > MAX_BODY {
        return Err("request body too large".into());
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).map_err(|e| e.to_string())?;
    Ok(Request { method, path, body })
}

fn respond(stream: &mut TcpStream, status: &str, kind: &str, body: &[u8]) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn handle(
    mut stream: TcpStream,
    shared: &Shared,
    commands: &Sender<Command>,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let request = match read_request(&mut stream) {
        Ok(r) => r,
        Err(e) => {
            let message = format!("{e}\n");
            return respond(
                &mut stream,
                "400 Bad Request",
                "text/plain",
                message.as_bytes(),
            );
        }
    };
    let path = request.path.split('?').next().unwrap_or("");
    let text = "text/plain; charset=utf-8";
    let gone = || std::io::Error::other("the game has stopped");
    match (request.method.as_str(), path) {
        ("GET", "/") | ("GET", "/index.html") => respond(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            PAGE.as_bytes(),
        ),
        ("GET", "/frame") => {
            let json = shared.lock().1.clone();
            respond(&mut stream, "200 OK", "application/json", json.as_bytes())
        }
        ("GET", "/stream") => stream_frames(stream, shared),
        ("POST", "/input") => {
            let body = String::from_utf8_lossy(&request.body).into_owned();
            let (reply, answer) = mpsc::channel();
            commands
                .send(Command::Input(body, reply))
                .map_err(|_| gone())?;
            let errors = answer.recv().map_err(|_| gone())?;
            if errors.is_empty() {
                respond(&mut stream, "204 No Content", text, b"")
            } else {
                respond(
                    &mut stream,
                    "400 Bad Request",
                    text,
                    errors.join("\n").as_bytes(),
                )
            }
        }
        ("POST", "/exec") => {
            let body = String::from_utf8_lossy(&request.body).into_owned();
            let (reply, answer) = mpsc::channel();
            commands
                .send(Command::Exec(body, reply))
                .map_err(|_| gone())?;
            let (ok, out) = answer.recv().map_err(|_| gone())?;
            let mut body = out.join("\n");
            body.push('\n');
            let status = if ok { "200 OK" } else { "400 Bad Request" };
            respond(&mut stream, status, text, body.as_bytes())
        }
        ("GET", "/sounds") => {
            let (reply, answer) = mpsc::channel();
            commands.send(Command::Sounds(reply)).map_err(|_| gone())?;
            let json = answer.recv().map_err(|_| gone())?;
            respond(&mut stream, "200 OK", "application/json", json.as_bytes())
        }
        ("GET", "/image") => {
            let query = request.path.split_once('?').map_or("", |(_, q)| q);
            let image = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("i="))
                .map(percent_decode)
                .unwrap_or_default();
            let (reply, answer) = mpsc::channel();
            commands
                .send(Command::Image(image, reply))
                .map_err(|_| gone())?;
            match answer.recv().map_err(|_| gone())? {
                Some((file, bytes)) => {
                    let lower = file.to_ascii_lowercase();
                    let kind = if lower.ends_with(".png") {
                        "image/png"
                    } else if lower.ends_with(".gif") {
                        "image/gif"
                    } else if lower.ends_with(".webp") {
                        "image/webp"
                    } else {
                        "image/jpeg"
                    };
                    respond(&mut stream, "200 OK", kind, &bytes)
                }
                None => respond(&mut stream, "404 Not Found", text, b"no such image\n"),
            }
        }
        ("GET", "/audio") => {
            let query = request.path.split_once('?').map_or("", |(_, q)| q);
            let sound = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("s="))
                .map(percent_decode)
                .unwrap_or_default();
            let (reply, answer) = mpsc::channel();
            commands
                .send(Command::Audio(sound, reply))
                .map_err(|_| gone())?;
            match answer.recv().map_err(|_| gone())? {
                Some((file, bytes)) => {
                    let lower = file.to_ascii_lowercase();
                    let kind = if lower.ends_with(".ogg") {
                        "audio/ogg"
                    } else if lower.ends_with(".mp3") {
                        "audio/mpeg"
                    } else {
                        "audio/wav"
                    };
                    respond(&mut stream, "200 OK", kind, &bytes)
                }
                None => respond(&mut stream, "404 Not Found", text, b"no such sound file\n"),
            }
        }
        ("GET", "/model") => {
            let query = request.path.split_once('?').map_or("", |(_, q)| q);
            let file = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("f="))
                .map(percent_decode)
                .unwrap_or_default();
            let (reply, answer) = mpsc::channel();
            commands
                .send(Command::Model(file, reply))
                .map_err(|_| gone())?;
            match answer.recv().map_err(|_| gone())? {
                Some(json) => respond(&mut stream, "200 OK", "application/json", json.as_bytes()),
                None => respond(&mut stream, "404 Not Found", text, b"no such model\n"),
            }
        }
        ("GET", "/screenshot.png") => {
            let query = request.path.split_once('?').map_or("", |(_, q)| q);
            let size = |key: &str, default: usize, max: usize| {
                query
                    .split('&')
                    .find_map(|kv| kv.strip_prefix(key)?.strip_prefix('='))
                    .and_then(|v| v.parse::<usize>().ok())
                    .map_or(default, |v| v.clamp(16, max))
            };
            let (width, height) = (size("w", 640, 1920), size("h", 360, 1080));
            let (reply, answer) = mpsc::channel();
            commands
                .send(Command::Screenshot(width, height, reply))
                .map_err(|_| gone())?;
            let png = answer.recv().map_err(|_| gone())?;
            respond(&mut stream, "200 OK", "image/png", &png)
        }
        ("GET" | "POST", _) => respond(&mut stream, "404 Not Found", text, b"not found\n"),
        _ => respond(
            &mut stream,
            "405 Method Not Allowed",
            text,
            b"method not allowed\n",
        ),
    }
}

/// A URL query value with its `%XX` escapes and `+` decoded.
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                (Some(h), Some(l)) => {
                    out.push((h * 16 + l) as u8);
                    i += 3;
                    continue;
                }
                _ => out.push(b'%'),
            },
            b'+' => out.push(b' '),
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Sends each new frame as a server-sent event until the client goes away.
fn stream_frames(mut stream: TcpStream, shared: &Shared) -> std::io::Result<()> {
    stream.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\n\
          Connection: keep-alive\r\n\r\nretry: 1000\n\n",
    )?;
    let mut sent = u64::MAX;
    loop {
        if shared.stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        let message = {
            let published = shared.lock();
            let (published, _) = shared
                .new_frame
                .wait_timeout_while(published, Duration::from_secs(2), |p| p.0 == sent)
                .unwrap_or_else(|e| e.into_inner());
            if published.0 == sent {
                None
            } else {
                sent = published.0;
                Some(published.1.clone())
            }
        };
        // A comment line keeps a paused stream alive and finds closed ones.
        let data = match message {
            Some(json) => format!("data: {json}\n\n"),
            None => ": idle\n\n".to_string(),
        };
        stream.write_all(data.as_bytes())?;
        stream.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCENE: &str = "\
spawn Actor Floor loc=0,0,-50 box=1000,1000,50 collision=block
spawn Pawn Hero loc=0,0,92.15 capsule=34,88 collision=block walk=0,0 player=true
hud hello
";

    #[test]
    fn the_page_is_self_contained_and_draws_through_a_depth_buffer() {
        // No external scripts or styles: the server serves only this page.
        assert!(!PAGE.contains("<script src") && !PAGE.contains("<link"));
        // The renderer fills an ImageData through its software depth buffer.
        let begin = PAGE.find("// ---- raster begin").unwrap();
        let end = PAGE.find("// ---- raster end").unwrap();
        let raster = &PAGE[begin..end];
        assert!(raster.contains("function makeRaster(w, h)"));
        assert!(raster.contains("new Float32Array(w * h)"));
        assert!(PAGE[end..].contains("new ImageData(raster.data"));
        assert_eq!(PAGE.matches("<script>").count(), 1);
    }

    /// Runs `play_raster_test.js` on the depth buffer when node is installed
    /// (it is no dependency: without node this checks nothing).
    #[test]
    fn the_depth_buffer_passes_its_script_checks_when_node_is_present() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src/");
        let run = std::process::Command::new("node")
            .arg(format!("{dir}play_raster_test.js"))
            .arg(format!("{dir}play.html"))
            .output();
        let Ok(out) = run else {
            eprintln!("node not found; the depth buffer's script checks were skipped");
            return;
        };
        assert!(
            out.status.success(),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// Draws frames of the sample games with the page's `renderFrame` (when
    /// node is installed) and with `unrealrs_engine::render`, and checks they
    /// make the same picture. The page gets shapes rounded to 1e-4 by the
    /// frame JSON, so a few edge pixels may differ.
    #[test]
    fn the_rust_renderer_draws_what_the_page_draws() {
        use unrealrs_engine::render;
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src/");
        let examples = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/");
        let tmp = std::env::temp_dir().join(format!("unrealrs_render_{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        for (scene, frames, input) in [
            ("collector.ues", 40, "press W"),
            ("arena.ues", 90, "press D"),
            ("collector_bp.ues", 200, "press A"),
            ("garden.ues", 60, "press W"),
            ("lanterns.ues", 90, "press W"),
        ] {
            let text = std::fs::read_to_string(format!("{examples}{scene}")).unwrap();
            let base = Some(std::path::PathBuf::from(examples));
            let mut game = Game::new(&text, crate::make_world, base).unwrap();
            game.input(input).unwrap();
            for _ in 0..frames {
                game.step(1.0 / 60.0);
            }
            game.refresh();
            let (w, h) = (480, 270);
            let frame_path = tmp.join("frame.json");
            let out_path = tmp.join("page.rgb");
            std::fs::write(&frame_path, &game.frame_json).unwrap();
            let models_path = tmp.join("models.json");
            let models: Vec<String> = game
                .session
                .world
                .models
                .iter()
                .map(|(file, m)| format!("{}:{}", json_str(file), m.to_json()))
                .collect();
            std::fs::write(&models_path, format!("{{{}}}", models.join(","))).unwrap();
            let run = std::process::Command::new("node")
                .arg(format!("{dir}play_render_test.js"))
                .arg(format!("{dir}play.html"))
                .arg(&frame_path)
                .arg(w.to_string())
                .arg(h.to_string())
                .arg(&out_path)
                .arg(&models_path)
                .output();
            let Ok(out) = run else {
                eprintln!("node not found; the renderer comparison was skipped");
                return;
            };
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            // The whole page script draws the frame without error too.
            let out = std::process::Command::new("node")
                .arg(format!("{dir}play_page_test.js"))
                .arg(format!("{dir}play.html"))
                .arg(&frame_path)
                .arg(&models_path)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            let page = std::fs::read(&out_path).unwrap();
            let world = &game.session.world;
            let view = world.player_view().unwrap();
            let image = render::render(&render::draw_list(world), &view, w, h);
            let ours: Vec<u8> = image.pixels.iter().flatten().copied().collect();
            assert_eq!(ours.len(), page.len());
            let differ = ours
                .chunks(3)
                .zip(page.chunks(3))
                .filter(|(a, b)| a != b)
                .count();
            assert!(
                differ * 1000 < w * h,
                "{scene} frame {frames}: {differ} of {} pixels differ",
                w * h
            );
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn page_input_moves_the_player_and_frames_carry_view_hud_and_shapes() {
        let mut game = Game::new(SCENE, World::new, None).unwrap();
        assert!(game.frame_json.contains("\"hud\":\"hello\""));
        assert!(game.frame_json.contains("\"k\":\"capsule\""));
        assert!(game
            .frame_json
            .contains("\"ui\":[],\"cursor\":false,\"fx\":[],\"sfx\":[],\"snd\":[],\"sv\":0}"));
        game.input("press W").unwrap();
        for _ in 0..30 {
            game.step(1.0 / 60.0);
        }
        game.refresh();
        let hero = game.session.world.find_actor("Hero").unwrap();
        assert!(game.session.world.location(hero).x > 50.0);
        assert!(game.frame_json.starts_with("{\"frame\":30,"));
        game.input("release W").unwrap();
        game.input("mouse 10 0").unwrap();
        assert!(game.input("press W;rm").is_err());
        assert!(game.input("mouse x 0").is_err());
    }

    #[test]
    fn a_game_mode_player_gets_the_default_input() {
        // The player comes from the game mode, as play begins: it must still
        // get the default mappings (it used to get none, so WASD did nothing).
        let scene = "\
spawn Actor Floor loc=0,0,-50 box=1000,1000,50 collision=block
spawn PlayerStart Start loc=0,0,100
gamemode GameModeBase
";
        let mut game = Game::new(scene, World::new, None).unwrap();
        let world = &game.session.world;
        let pc = world.player_controllers()[0];
        let controller = world.behavior::<PlayerController>(pc).unwrap();
        assert!(!controller.input.contexts.is_empty());
        game.input("press W").unwrap();
        game.step(1.0 / 60.0);
        let input = &game
            .session
            .world
            .behavior::<PlayerController>(pc)
            .unwrap()
            .input;
        assert!(input.action_value("IA_Move").y > 0.0);
    }

    #[test]
    fn serves_the_page_frames_and_input_over_http() {
        let mut game = Game::new(SCENE, World::new, None).unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let shared = Arc::new(Shared::new());
        let (sender, commands) = mpsc::channel();
        {
            let shared = Arc::clone(&shared);
            thread::spawn(move || accept(listener, &shared, &sender));
        }
        let client = thread::spawn(move || {
            let request = |text: &str| {
                let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
                s.write_all(text.as_bytes()).unwrap();
                let mut out = String::new();
                s.read_to_string(&mut out).unwrap();
                out
            };
            let page = request("GET / HTTP/1.1\r\nHost: x\r\n\r\n");
            assert!(page.starts_with("HTTP/1.1 200 OK") && page.contains("<canvas"));
            let frame = request("GET /frame HTTP/1.1\r\n\r\n");
            assert!(frame.contains("\"view\""), "{frame}");
            let body = "press W\nmouse 5 0\n";
            let input = request(&format!(
                "POST /input HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ));
            assert!(input.starts_with("HTTP/1.1 204"), "{input}");
            let bad = request("POST /input HTTP/1.1\r\nContent-Length: 4\r\n\r\nfly!");
            assert!(bad.starts_with("HTTP/1.1 400"), "{bad}");
            let exec = request("POST /exec HTTP/1.1\r\nContent-Length: 13\r\n\r\nhud done\nview");
            assert!(
                exec.starts_with("HTTP/1.1 200") && exec.contains("\"fov\":90"),
                "{exec}"
            );
            assert!(request("GET /nope HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 404"));
            assert!(request("garbage\r\n\r\n").starts_with("HTTP/1.1 405"));
            // A client that hangs up mid-request does not take the server down.
            let mut half = TcpStream::connect(("127.0.0.1", port)).unwrap();
            half.write_all(b"GET /fr").unwrap();
            drop(half);
            // The event stream sends frames as they come.
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.write_all(b"GET /stream HTTP/1.1\r\n\r\n").unwrap();
            let mut reader = BufReader::new(s);
            let mut seen = 0;
            let mut line = String::new();
            while seen < 3 {
                line.clear();
                reader.read_line(&mut line).unwrap();
                if line.starts_with("data: {\"frame\":") {
                    seen += 1;
                }
            }
            drop(reader);
            request("GET /frame HTTP/1.1\r\n\r\n")
        });
        let mut clock = FixedStepClock::new(1.0 / 60.0, 5);
        while !client.is_finished() {
            game.pump(&mut clock, &commands, &shared);
            thread::sleep(Duration::from_millis(2));
        }
        let last = client.join().unwrap();
        assert!(last.contains("\"hud\":\"done\""), "{last}");
        let hero = game.session.world.find_actor("Hero").unwrap();
        assert!(game.session.world.location(hero).x > 0.0);
    }
}
