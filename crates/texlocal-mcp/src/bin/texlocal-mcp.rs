//! The helper an agent's MCP client starts, as `TeXLocal.app/Contents/Helpers/texlocal-mcp`. It carries the client's
//! messages, a JSON line each, to the app's socket and the app's back, after a first line saying who started it and
//! where. While the app can't be reached it answers for it, so the client starts and lists the tools and each call
//! says what to do, and it reaches the app when it can: when the app opens, or, if the app lets agents start it,
//! by opening it.

use std::collections::HashSet;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

/// What the app answers that the helper answers for it, kept in step with the app by a test.
const OFFLINE: &str = include_str!("../../offline.json");
const SOCKET_FILE: &str = "mcp.sock";
const ALWAYS_FILE: &str = "always";
const APP_ID: &str = "com.texlocal.mac";
/// The id the helper gives the `initialize` it repeats to an app reached after the client started.
const REPLAYED: &str = "texlocal-replayed-initialize";
/// How long to wait for the app to open, and how often to open it at most.
const OPENING: Duration = Duration::from_secs(20);

enum Event {
    Client(String),
    ClientEnded,
    App(u64, String),
    AppEnded(u64),
}

struct App {
    stream: UnixStream,
    number: u64,
}

struct Bridge {
    socket: PathBuf,
    events: Sender<Event>,
    offline: Value,
    app: Option<App>,
    connections: u64,
    // The client's `initialize` and `initialized`, to repeat to an app reached later.
    initialize: Option<String>,
    initialized: Option<String>,
    // Whether the app's answer to a repeated `initialize` is still to come, so the client doesn't get it.
    skip_replayed: bool,
    // Whether the client started with `initialize`, before the protocol had results say their type.
    legacy: bool,
    // The client's requests the app hasn't answered, so they are answered if the app goes.
    pending: HashSet<String>,
    client_name: Option<String>,
    opened: Option<Instant>,
}

fn main() {
    let (events, received) = mpsc::channel();
    let client = events.clone();
    std::thread::spawn(move || {
        let stdin = io::stdin().lock();
        for line in stdin.lines() {
            let Ok(line) = line else { break };
            if !line.trim().is_empty() && client.send(Event::Client(line)).is_err() {
                return;
            }
        }
        let _ = client.send(Event::ClientEnded);
    });
    let mut bridge = Bridge {
        socket: socket(),
        events,
        offline: serde_json::from_str(OFFLINE).expect("offline.json is JSON"),
        app: None,
        connections: 0,
        initialize: None,
        initialized: None,
        skip_replayed: false,
        legacy: false,
        pending: HashSet::new(),
        client_name: None,
        opened: None,
    };
    for event in received {
        match event {
            Event::Client(line) => bridge.client_said(line),
            Event::ClientEnded => break,
            Event::App(number, line) => bridge.app_said(number, &line),
            Event::AppEnded(number) => bridge.app_ended(number),
        }
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// The app bundle the helper is in, as `TeXLocal.app/Contents/Helpers/texlocal-mcp`.
fn bundle() -> Option<PathBuf> {
    let exe = std::fs::canonicalize(std::env::current_exe().ok()?).ok()?;
    let app = exe.parent()?.parent()?.parent()?;
    let is_app = app.extension().is_some_and(|ext| ext == "app");
    is_app.then(|| app.to_owned())
}

fn bundle_id(app: &Path) -> Option<String> {
    let plist = app.join("Contents/Info.plist");
    let out = Command::new("/usr/bin/plutil")
        .args(["-extract", "CFBundleIdentifier", "raw", "-o", "-"])
        .arg(plist)
        .output()
        .ok()?;
    let id = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (out.status.success() && !id.is_empty()).then_some(id)
}

/// The app's socket: in its state folder, which is named for its bundle id as the app's is.
fn socket() -> PathBuf {
    let var = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(socket) = var("TEXLOCAL_MCP_SOCKET") {
        return socket.into();
    }
    let state = var("TEXLOCAL_STATE").map(PathBuf::from).unwrap_or_else(|| {
        let id = bundle().and_then(|app| bundle_id(&app));
        let support = home().join("Library/Application Support");
        support.join(id.as_deref().unwrap_or(APP_ID))
    });
    state.join("agents").join(SOCKET_FILE)
}

/// The name of the program that started the helper, such as `claude` or `codex`, or the client's own name for itself
/// when the program is only what runs it.
fn program(client: Option<&str>) -> String {
    let parent = std::os::unix::process::parent_id().to_string();
    let out = Command::new("ps")
        .args(["-o", "comm=", "-p", &parent])
        .output();
    let name = out
        .ok()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned());
    let name = name.as_deref().map(Path::new).and_then(Path::file_name);
    let name = name
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let runner = [
        "node", "bun", "deno", "python", "python3", "sh", "bash", "zsh", "env", "uv", "npx",
    ];
    match client {
        Some(client) if name.is_empty() || runner.contains(&name.as_str()) => client.to_owned(),
        _ => name,
    }
}

fn hello(client: Option<&str>) -> String {
    let cwd = std::env::current_dir().ok();
    let project_dir = std::env::var_os("CLAUDE_PROJECT_DIR").map(PathBuf::from);
    let hello =
        json!({ "texlocal": 1, "cwd": cwd, "projectDir": project_dir, "program": program(client) });
    format!("{hello}\n")
}

fn id_key(message: &Value) -> Option<String> {
    message.get("id").map(Value::to_string)
}

impl Bridge {
    fn send_client(&self, message: &Value) {
        let mut out = io::stdout().lock();
        let _ = writeln!(out, "{message}");
        let _ = out.flush();
    }

    fn connect(&mut self) -> bool {
        let Ok(mut stream) = UnixStream::connect(&self.socket) else {
            return false;
        };
        let mut start = hello(self.client_name.as_deref());
        if let (Some(initialize), Some(initialized)) = (&self.initialize, &self.initialized) {
            start.push_str(&format!("{initialize}\n{initialized}\n"));
        }
        let Ok(reader) = stream.try_clone() else {
            return false;
        };
        if stream.write_all(start.as_bytes()).is_err() {
            return false;
        }
        self.skip_replayed = self.initialized.is_some();
        self.connections += 1;
        let number = self.connections;
        let events = self.events.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(reader).lines() {
                let Ok(line) = line else { break };
                if events.send(Event::App(number, line)).is_err() {
                    return;
                }
            }
            let _ = events.send(Event::AppEnded(number));
        });
        self.app = Some(App { stream, number });
        true
    }

    /// Opens the app if it lets agents start it, and waits for it to listen.
    fn open_app(&mut self) -> bool {
        let always = self.socket.with_file_name(ALWAYS_FILE).exists();
        let recently = self.opened.is_some_and(|opened| opened.elapsed() < OPENING);
        let Some(app) = bundle().filter(|_| always && !recently) else {
            return false;
        };
        self.opened = Some(Instant::now());
        if Command::new("/usr/bin/open")
            .arg("-g")
            .arg(app)
            .status()
            .is_err()
        {
            return false;
        }
        let deadline = Instant::now() + OPENING;
        while Instant::now() < deadline {
            if self.connect() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        false
    }

    fn client_said(&mut self, line: String) {
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            let error = json!({ "code": -32700, "message": "Parse error" });
            return self.send_client(&json!({ "jsonrpc": "2.0", "id": null, "error": error }));
        };
        let method = message.get("method").and_then(Value::as_str);
        let request = method.is_some() && message.get("id").is_some();
        match method {
            Some("initialize") => {
                self.legacy = true;
                let params = &message["params"];
                self.client_name = params["clientInfo"]["name"].as_str().map(str::to_owned);
                let mut replayed = message.clone();
                replayed["id"] = json!(REPLAYED);
                self.initialize = Some(replayed.to_string());
            }
            Some("notifications/initialized") => self.initialized = Some(line.clone()),
            Some(_) if self.client_name.is_none() => {
                let meta = &message["params"]["_meta"]["io.modelcontextprotocol/clientInfo"];
                self.client_name = meta["name"].as_str().map(str::to_owned);
            }
            _ => {}
        }
        if self.app.is_none() && request {
            let _ = self.connect() || (method == Some("tools/call") && self.open_app());
        }
        if let Some(app) = &mut self.app {
            // The app's answer comes through the same loop as this, so it can't arrive before the request is pending;
            // a request whose write failed is answered here, not also as pending when the app is gone.
            if writeln!(app.stream, "{line}").is_ok() {
                if request && let Some(key) = id_key(&message) {
                    self.pending.insert(key);
                }
                return;
            }
            let number = app.number;
            self.app_ended(number);
        }
        if request {
            self.answer(&message);
        }
    }

    fn app_said(&mut self, number: u64, line: &str) {
        if self.app.as_ref().is_none_or(|app| app.number != number) {
            return;
        }
        let message: Option<Value> = serde_json::from_str(line).ok();
        if let Some(message) = &message
            && message.get("method").is_none()
        {
            if self.skip_replayed && message["id"] == REPLAYED {
                self.skip_replayed = false;
                return;
            }
            if let Some(key) = id_key(message) {
                self.pending.remove(&key);
            }
        }
        let mut out = io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }

    fn app_ended(&mut self, number: u64) {
        if self.app.as_ref().is_none_or(|app| app.number != number) {
            return;
        }
        self.app = None;
        for key in std::mem::take(&mut self.pending) {
            let id: Value = serde_json::from_str(&key).unwrap_or(Value::Null);
            let error = json!({ "code": -32603, "message": "TeXLocal closed before it answered." });
            self.send_client(&json!({ "jsonrpc": "2.0", "id": id, "error": error }));
        }
    }

    /// Answers a request for the app while it can't be reached.
    fn answer(&self, request: &Value) {
        let id = request["id"].clone();
        let offline = &self.offline;
        let result = match request["method"].as_str().unwrap_or_default() {
            "initialize" => {
                let mut result = offline["initialize"].clone();
                let asked = request["params"]["protocolVersion"]
                    .as_str()
                    .unwrap_or_default();
                let known = ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];
                if known.contains(&asked) {
                    result["protocolVersion"] = json!(asked);
                }
                Some(result)
            }
            "server/discover" => Some(offline["discover"].clone()),
            "ping" => Some(json!({})),
            "tools/list" => Some(self.shaped(&offline["tools"])),
            "tools/call" => Some(self.shaped(&offline["closed"])),
            _ => None,
        };
        let reply = match result {
            Some(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            None => {
                let error = json!({ "code": -32601, "message": "Method not found" });
                json!({ "jsonrpc": "2.0", "id": id, "error": error })
            }
        };
        self.send_client(&reply);
    }

    /// A result as the protocol the client chose has it: one begun with `initialize` doesn't say its type.
    fn shaped(&self, result: &Value) -> Value {
        let mut result = result.clone();
        if self.legacy
            && let Some(fields) = result.as_object_mut()
        {
            let keep =
                |key: &String| !matches!(key.as_str(), "resultType" | "ttlMs" | "cacheScope");
            let kept: Map<String, Value> = fields
                .iter()
                .filter(|(key, _)| keep(key))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            *fields = kept;
        }
        result
    }
}
