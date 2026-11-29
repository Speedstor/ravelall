//! Control client: a second tmux client in control mode, attached to the same
//! session as the PTY client. It is told about window changes, answers
//! queries and runs commands. It never receives pane output and never affects
//! window size.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::pty::{server_args, tmux_bin};

const WINDOW_FORMAT: &str =
    "#{session_id}\t#{session_name}\t#{window_id}\t#{window_index}\t#{window_active}\t#{window_name}";

#[derive(Clone, Serialize)]
struct Window {
    id: String,
    index: u32,
    active: bool,
    name: String,
}

#[derive(Clone, Serialize)]
struct TmuxState {
    session_id: String,
    session_name: String,
    windows: Vec<Window>,
}

/// What to do with the reply to a command we sent. tmux answers commands in
/// the order they were sent, so a queue is enough to match them up.
enum Reply {
    Ignore,
    Windows,
}

struct Sender {
    stdin: ChildStdin,
    pending: VecDeque<Reply>,
}

impl Sender {
    fn send(&mut self, command: &str, reply: Reply) {
        if writeln!(self.stdin, "{command}").is_ok() && self.stdin.flush().is_ok() {
            self.pending.push_back(reply);
        }
    }
}

struct Control {
    child: Child,
    sender: Arc<Mutex<Sender>>,
}

#[derive(Default)]
pub struct ControlState {
    control: Mutex<Option<Control>>,
}

fn tmux_command() -> Result<Command, String> {
    let mut cmd = Command::new(tmux_bin()?);
    cmd.args(server_args());
    cmd.env_remove("TMUX");
    cmd.env_remove("TMUX_PANE");
    Ok(cmd)
}

/// Run one tmux command to completion and return its output.
fn oneshot(args: &[&str]) -> Option<String> {
    let out = tmux_command()
        .ok()?
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Find the PTY client by its process id. Returns (client name, session id).
/// The client takes a moment to register with the server, so retry briefly.
fn find_pty_client(pid: u32) -> Option<(String, String)> {
    for _ in 0..50 {
        let listing = oneshot(&[
            "list-clients",
            "-F",
            "#{client_pid}\t#{client_name}\t#{session_id}",
        ]);
        for line in listing.unwrap_or_default().lines() {
            let mut parts = line.splitn(3, '\t');
            if parts.next() == Some(pid.to_string().as_str()) {
                if let (Some(name), Some(session)) = (parts.next(), parts.next()) {
                    if !session.is_empty() {
                        return Some((name.to_string(), session.to_string()));
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    None
}

fn parse_windows(lines: &[String]) -> Option<TmuxState> {
    let mut state: Option<TmuxState> = None;
    for line in lines {
        let parts: Vec<&str> = line.splitn(6, '\t').collect();
        let [session_id, session_name, id, index, active, name] = parts[..] else {
            continue;
        };
        let state = state.get_or_insert_with(|| TmuxState {
            session_id: session_id.to_string(),
            session_name: session_name.to_string(),
            windows: Vec::new(),
        });
        state.windows.push(Window {
            id: id.to_string(),
            index: index.parse().unwrap_or(0),
            active: active == "1",
            name: name.to_string(),
        });
    }
    state
}

/// Start the control client for the session the PTY client (process `pid`)
/// is attached to. Replaces any earlier control client.
pub fn start(app: AppHandle, pty_pid: u32) {
    std::thread::spawn(move || {
        let Some((pty_client, session_id)) = find_pty_client(pty_pid) else {
            eprintln!("control: PTY client {pty_pid} did not appear in tmux list-clients");
            return;
        };
        if let Err(e) = spawn_control(&app, pty_client, &session_id) {
            eprintln!("control: {e}");
        }
    });
}

fn spawn_control(app: &AppHandle, pty_client: String, session_id: &str) -> Result<(), String> {
    let mut child = tmux_command()?
        .args(["-C", "attach-session", "-t", session_id])
        // no-output: do not send pane output. ignore-size: this client's
        // size must not influence window size.
        .args(["-f", "no-output,ignore-size"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not start control client: {e}"))?;

    let stdin = child.stdin.take().ok_or("control client has no stdin")?;
    let stdout = child.stdout.take().ok_or("control client has no stdout")?;
    let sender = Arc::new(Mutex::new(Sender {
        stdin,
        pending: VecDeque::new(),
    }));

    let state = app.state::<ControlState>();
    if let Some(mut old) = state.control.lock().unwrap().replace(Control {
        child,
        sender: sender.clone(),
    }) {
        let _ = old.child.kill();
        let _ = old.child.wait();
    }

    let app = app.clone();
    std::thread::spawn(move || {
        read_loop(app, BufReader::new(stdout), sender, pty_client)
    });
    Ok(())
}

fn request_windows(sender: &Mutex<Sender>) {
    sender.lock().unwrap().send(
        &format!("list-windows -F '{WINDOW_FORMAT}'"),
        Reply::Windows,
    );
}

fn read_loop(
    app: AppHandle,
    mut reader: impl BufRead,
    sender: Arc<Mutex<Sender>>,
    pty_client: String,
) {
    request_windows(&sender);

    // Some(..) while inside a %begin ... %end block: whether the block answers
    // one of our own commands, and the lines collected so far.
    let mut block: Option<(bool, Vec<String>)> = None;
    let mut raw = Vec::new();

    loop {
        raw.clear();
        match reader.read_until(b'\n', &mut raw) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let line = String::from_utf8_lossy(&raw);
        let line = line.trim_end_matches(['\n', '\r']);

        if let Some((mine, lines)) = block.as_mut() {
            let ended = line.starts_with("%end ");
            if !ended && !line.starts_with("%error ") {
                lines.push(line.to_string());
                continue;
            }
            let (mine, lines) = (*mine, std::mem::take(lines));
            block = None;
            if !mine {
                continue;
            }
            let reply = sender.lock().unwrap().pending.pop_front();
            if let (Some(Reply::Windows), true) = (reply, ended) {
                if let Some(state) = parse_windows(&lines) {
                    let _ = app.emit("tmux-state", state);
                }
            }
            continue;
        }

        let mut words = line.split(' ');
        match words.next().unwrap_or("") {
            "%begin" => {
                // "%begin <time> <number> <flags>": flags is 1 when the block
                // answers a command sent by this client.
                let mine = words.nth(2) == Some("1");
                block = Some((mine, Vec::new()));
            }
            // "%client-session-changed <client> <session id> <name>": if the
            // PTY client moved to another session, follow it.
            "%client-session-changed" => {
                if words.next() == Some(pty_client.as_str()) {
                    if let Some(id) = words.next().filter(|id| is_id(id, '$')) {
                        sender
                            .lock()
                            .unwrap()
                            .send(&format!("switch-client -t '{id}'"), Reply::Ignore);
                    }
                }
            }
            "%session-changed"
            | "%session-renamed"
            | "%session-window-changed"
            | "%window-add"
            | "%window-close"
            | "%window-renamed"
            | "%unlinked-window-close" => request_windows(&sender),
            "%exit" => break,
            _ => {}
        }
    }
}

/// True for tmux ids such as `@12` (windows) or `$3` (sessions).
fn is_id(text: &str, sigil: char) -> bool {
    text.strip_prefix(sigil)
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn send(state: &ControlState, command: &str) -> Result<(), String> {
    let control = state.control.lock().unwrap();
    let control = control.as_ref().ok_or("control client not running")?;
    control.sender.lock().unwrap().send(command, Reply::Ignore);
    Ok(())
}

#[tauri::command]
pub fn tmux_select_window(state: State<'_, ControlState>, id: String) -> Result<(), String> {
    if !is_id(&id, '@') {
        return Err(format!("not a window id: {id}"));
    }
    send(&state, &format!("select-window -t '{id}'"))
}

#[tauri::command]
pub fn tmux_new_window(state: State<'_, ControlState>) -> Result<(), String> {
    send(&state, "new-window")
}

/// Called when the app quits: stop the control client.
pub fn shutdown(app: &AppHandle) {
    let state = app.state::<ControlState>();
    if let Some(mut control) = state.control.lock().unwrap().take() {
        let _ = control.child.kill();
        let _ = control.child.wait();
    }
}
