//! Control client: a second tmux client in control mode, attached to the same
//! session as the PTY client. It is told about window changes, answers
//! queries and runs commands. It never receives pane output and never affects
//! window size.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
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

/// Pane position and size are in terminal cells, relative to the window.
#[derive(Clone, Serialize)]
struct Pane {
    id: String,
    window_id: String,
    index: u32,
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    /// "working", "waiting" or "idle" when a coding agent runs in the pane.
    /// Set by the agent's hooks as the pane option @ravelall_state.
    agent: Option<String>,
    /// Process id of the agent, recorded by the same hooks.
    #[serde(skip)]
    agent_pid: Option<i32>,
    /// True when the pane is on screen: its window is the current one and,
    /// if that window is zoomed, it is the zoomed pane.
    visible: bool,
    /// Name the user gave the bird, kept as the pane option @ravelall_name.
    /// Empty when there is none; the bird then goes by the pane title.
    name: String,
    /// True for the session started from the cat, which knows about the
    /// others (pane option @ravelall_ask, set by the hooks).
    ask: bool,
    /// True when the user said they are waiting on this agent: when it
    /// finishes, the hooks set it to waiting instead of idle (pane option
    /// @ravelall_watch, 1 until then and "done" after).
    watch: bool,
    /// The agent session's transcript file, recorded by the hooks.
    #[serde(skip)]
    transcript: String,
    /// Working directory of the program in the pane.
    #[serde(skip)]
    path: String,
    title: String,
}

#[derive(Clone, Serialize)]
struct TmuxState {
    session_id: String,
    session_name: String,
    windows: Vec<Window>,
    panes: Vec<Pane>,
}

const PANE_FORMAT: &str = "#{pane_id}\t#{window_id}\t#{pane_index}\t#{pane_left}\t#{pane_top}\t#{pane_width}\t#{pane_height}\t#{@ravelall_state}\t#{@ravelall_pid}\t#{?window_active,#{?window_zoomed_flag,#{pane_active},1},0}\t#{@ravelall_name}\t#{@ravelall_ask}\t#{@ravelall_watch}\t#{@ravelall_transcript}\t#{pane_current_path}\t#{pane_title}";

/// tmux tells us when this changes for any pane of the session, without the
/// app polling. The value itself is not used: any change triggers a re-read.
const SUBSCRIPTION: &str = "ravelall:%*:#{@ravelall_state} #{@ravelall_name} #{@ravelall_watch} #{pane_title}";

/// What to do with the reply to a command we sent. tmux answers commands in
/// the order they were sent, so a queue is enough to match them up.
enum Reply {
    Ignore,
    Windows,
    Panes,
}

struct Sender {
    stdin: ChildStdin,
    pending: VecDeque<Reply>,
    /// Sessions whose tmux status line this app turned off. The app draws
    /// its own bar; the setting is undone when the app quits.
    status_hidden: Vec<String>,
}

impl Sender {
    fn send(&mut self, command: &str, reply: Reply) {
        if writeln!(self.stdin, "{command}").is_ok() && self.stdin.flush().is_ok() {
            self.pending.push_back(reply);
        }
    }

    /// Turn off tmux's own status line for a session (`id` is `$<number>`).
    fn hide_status(&mut self, id: &str) {
        self.send(&format!("set-option -t '{id}' status off"), Reply::Ignore);
        if !self.status_hidden.iter().any(|s| s == id) {
            self.status_hidden.push(id.to_string());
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
            panes: Vec::new(),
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

fn parse_panes(lines: &[String]) -> Vec<Pane> {
    let mut panes = Vec::new();
    for line in lines {
        let parts: Vec<&str> = line.splitn(16, '\t').collect();
        let [id, window_id, index, left, top, width, height, agent, pid, visible, name, ask, watch, transcript, path, title] =
            parts[..]
        else {
            continue;
        };
        let number = |text: &str| text.parse().unwrap_or(0);
        panes.push(Pane {
            id: id.to_string(),
            window_id: window_id.to_string(),
            index: number(index),
            left: number(left),
            top: number(top),
            width: number(width),
            height: number(height),
            agent: matches!(agent, "working" | "waiting" | "idle").then(|| agent.to_string()),
            agent_pid: pid.parse().ok().filter(|pid| *pid > 1),
            visible: visible == "1",
            name: name.to_string(),
            ask: ask == "1",
            watch: watch == "1",
            transcript: transcript.to_string(),
            path: path.to_string(),
            title: title.to_string(),
        });
    }
    panes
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
        status_hidden: Vec::new(),
    }));
    // Carry over sessions an earlier control client hid the status line of,
    // so that quitting still restores them.
    let state = app.state::<ControlState>();
    if let Some(old) = state.control.lock().unwrap().as_ref() {
        let hidden = old.sender.lock().unwrap().status_hidden.clone();
        sender.lock().unwrap().status_hidden = hidden;
    }
    sender.lock().unwrap().hide_status(session_id);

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

/// Ask for the session's windows and panes. The two replies arrive in this
/// order and are sent to the webview together.
fn request_state(sender: &Mutex<Sender>) {
    let mut sender = sender.lock().unwrap();
    sender.send(
        &format!("list-windows -F '{WINDOW_FORMAT}'"),
        Reply::Windows,
    );
    sender.send(&format!("list-panes -s -F '{PANE_FORMAT}'"), Reply::Panes);
}

fn read_loop(
    app: AppHandle,
    mut reader: impl BufRead,
    sender: Arc<Mutex<Sender>>,
    pty_client: String,
) {
    sender
        .lock()
        .unwrap()
        .send(&format!("refresh-client -B '{SUBSCRIPTION}'"), Reply::Ignore);
    request_state(&sender);

    // Agents that end without their SessionEnd hook (killed, crashed) leave
    // their state on the pane. A watcher thread clears it once the recorded
    // process is gone.
    let agents: Arc<Mutex<Vec<(String, i32)>>> = Arc::default();
    let running = Arc::new(AtomicBool::new(true));
    {
        let (agents, running, sender) = (agents.clone(), running.clone(), sender.clone());
        std::thread::spawn(move || {
            while running.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_secs(3));
                let gone: Vec<String> = agents
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|(_, pid)| !process_exists(*pid))
                    .map(|(pane, _)| pane.clone())
                    .collect();
                for pane in gone {
                    let mut sender = sender.lock().unwrap();
                    sender.send(
                        &format!("set-option -p -u -t '{pane}' @ravelall_state"),
                        Reply::Ignore,
                    );
                    for option in ["@ravelall_pid", "@ravelall_transcript", "@ravelall_ask", "@ravelall_watch"] {
                        sender.send(
                            &format!("set-option -p -u -t '{pane}' {option}"),
                            Reply::Ignore,
                        );
                    }
                }
            }
        });
    }

    // What the session index file holds, so it is rewritten only on change.
    let mut index = String::new();

    // The window list waits here for the pane list that follows it.
    let mut windows: Option<TmuxState> = None;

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
            match reply {
                Some(Reply::Windows) if ended => windows = parse_windows(&lines),
                Some(Reply::Panes) if ended => {
                    if let Some(mut state) = windows.take() {
                        state.panes = parse_panes(&lines);
                        *agents.lock().unwrap() = state
                            .panes
                            .iter()
                            .filter(|p| p.agent.is_some() && is_id(&p.id, '%'))
                            .filter_map(|p| Some((p.id.clone(), p.agent_pid?)))
                            .collect();
                        let text = session_index(&state);
                        if text != index {
                            if let Ok(dir) = files_dir(&app) {
                                let _ = std::fs::write(dir.join(index_name()), &text);
                            }
                            index = text;
                        }
                        let _ = app.emit("tmux-state", state);
                    }
                }
                _ => {}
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
                        let mut sender = sender.lock().unwrap();
                        sender.send(&format!("switch-client -t '{id}'"), Reply::Ignore);
                        sender.hide_status(id);
                    }
                }
            }
            "%session-changed"
            | "%session-renamed"
            | "%session-window-changed"
            | "%window-add"
            | "%window-close"
            | "%window-renamed"
            | "%unlinked-window-close"
            | "%layout-change"
            | "%subscription-changed" => request_state(&sender),
            "%exit" => break,
            _ => {}
        }
    }
    running.store(false, Ordering::Relaxed);
}

fn process_exists(pid: i32) -> bool {
    // Signal 0 checks for existence without sending anything. A process we
    // may not signal (EPERM) still exists.
    let signalled = unsafe { libc::kill(pid, 0) == 0 };
    signalled || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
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

/// Give the bird in a pane a name of the user's choosing. It is stored on the
/// pane, so it outlives the app and whatever title the agent writes. An empty
/// name removes it.
#[tauri::command]
pub fn tmux_name_bird(
    state: State<'_, ControlState>,
    pane: String,
    name: String,
) -> Result<(), String> {
    if !is_id(&pane, '%') {
        return Err(format!("not a pane id: {pane}"));
    }
    // One line of plain text: no control characters (a tab would break the
    // pane listing), at most 40 characters.
    let name: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(40)
        .collect::<String>()
        .trim()
        .to_string();
    let command = if name.is_empty() {
        format!("set-option -p -u -t '{pane}' @ravelall_name")
    } else {
        // Inside single quotes tmux takes everything literally except the
        // quote itself.
        let quoted = name.replace('\'', "'\\''");
        format!("set-option -p -t '{pane}' @ravelall_name '{quoted}'")
    };
    let control = state.control.lock().unwrap();
    let control = control.as_ref().ok_or("control client not running")?;
    control.sender.lock().unwrap().send(&command, Reply::Ignore);
    // Show it at once rather than at tmux's next subscription check.
    request_state(&control.sender);
    Ok(())
}

/// Set a bird's state by hand, from its menu. It is written where the hooks
/// write it, so the agent's next hook replaces it. It also ends any "I'm
/// waiting on it", which would otherwise turn idle back into waiting.
#[tauri::command]
pub fn tmux_set_bird_state(
    state: State<'_, ControlState>,
    pane: String,
    agent: String,
) -> Result<(), String> {
    if !is_id(&pane, '%') {
        return Err(format!("not a pane id: {pane}"));
    }
    if !["working", "waiting", "idle"].contains(&agent.as_str()) {
        return Err(format!("not a state: {agent}"));
    }
    let control = state.control.lock().unwrap();
    let control = control.as_ref().ok_or("control client not running")?;
    control.sender.lock().unwrap().send(
        &format!("set-option -p -t '{pane}' @ravelall_state {agent}"),
        Reply::Ignore,
    );
    control.sender.lock().unwrap().send(
        &format!("set-option -p -u -t '{pane}' @ravelall_watch"),
        Reply::Ignore,
    );
    // Show it at once rather than at tmux's next subscription check.
    request_state(&control.sender);
    Ok(())
}

/// "I'm waiting on it", from a bird's menu: when the agent finishes, its
/// hooks set the pane to waiting instead of idle. `on: false` takes it back.
#[tauri::command]
pub fn tmux_watch_bird(state: State<'_, ControlState>, pane: String, on: bool) -> Result<(), String> {
    if !is_id(&pane, '%') {
        return Err(format!("not a pane id: {pane}"));
    }
    let command = if on {
        format!("set-option -p -t '{pane}' @ravelall_watch 1")
    } else {
        format!("set-option -p -u -t '{pane}' @ravelall_watch")
    };
    let control = state.control.lock().unwrap();
    let control = control.as_ref().ok_or("control client not running")?;
    control.sender.lock().unwrap().send(&command, Reply::Ignore);
    request_state(&control.sender);
    Ok(())
}

// ---- the session started from the cat ----

/// Where the app keeps the files that session reads. Created if missing.
fn files_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().app_cache_dir().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(dir)
}

// File names carry the app's process id, so two running copies of the app
// (say a development build beside the installed one) do not share them.
fn index_name() -> String {
    format!("sessions-{}.md", std::process::id())
}
fn prompt_name() -> String {
    format!("ask-prompt-{}.md", std::process::id())
}
fn launcher_name() -> String {
    format!("ask-{}.sh", std::process::id())
}

/// The name a bird goes by: the user's name for it, else the pane title
/// without the status glyph Claude Code puts in front.
fn bird_name(pane: &Pane) -> &str {
    if !pane.name.is_empty() {
        return &pane.name;
    }
    let title = pane.title.trim_start_matches(|c: char| !c.is_alphanumeric());
    if title.is_empty() {
        pane.title.trim()
    } else {
        title.trim()
    }
}

/// The list of agent sessions, as the text of the index file.
fn session_index(state: &TmuxState) -> String {
    let mut text = format!(
        "# Claude Code sessions in tmux session \"{}\"\n\n\
         The ravelall app rewrites this file whenever something changes.\n",
        state.session_name
    );
    let mut any = false;
    for pane in state.panes.iter().filter(|p| !p.ask) {
        let Some(agent) = &pane.agent else { continue };
        any = true;
        let window = state
            .windows
            .iter()
            .find(|w| w.id == pane.window_id)
            .map(|w| format!("{} {}", w.index, w.name))
            .unwrap_or_default();
        let agent = if agent == "waiting" { "waiting on the user" } else { agent };
        text.push_str(&format!(
            "\n## {}\n- state: {agent}\n- tmux window: {window} (pane {})\n- folder: {}\n- transcript: {}\n",
            bird_name(pane),
            pane.id,
            pane.path,
            if pane.transcript.is_empty() { "not known yet" } else { &pane.transcript },
        ));
    }
    if !any {
        text.push_str("\nNo sessions are running.\n");
    }
    text
}

/// Quote for a POSIX shell, and for tmux's command parser, which treats
/// single quotes the same way.
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Open a new tmux window running a Claude Code session that knows about the
/// other sessions: it is pointed at the index file and may read their
/// transcripts. It can read and search files and nothing else.
#[tauri::command]
pub fn tmux_ask_window(app: AppHandle, state: State<'_, ControlState>) -> Result<(), String> {
    let dir = files_dir(&app)?;
    let home = std::env::var("HOME").map_err(|_| "HOME is not set".to_string())?;
    let index = dir.join(index_name());
    let prompt = dir.join(prompt_name());
    let launcher = dir.join(launcher_name());
    let transcripts = format!("{home}/.claude/projects");

    std::fs::write(
        &prompt,
        format!(
            "You were started from the ravelall app to answer questions about the other \
             Claude Code sessions running in this tmux session.\n\n\
             The file {index} lists them: name, state, folder and transcript path. The app \
             keeps it up to date, so read it again whenever the current state matters. The \
             user refers to sessions by those names, often loosely.\n\n\
             A transcript is a JSONL file with one message or tool call per line, and can be \
             very large. Open one only when a question needs what that session did, and then \
             search it or read its end before reading more. You cannot change anything; you \
             can read and search files.\n",
            index = index.display()
        ),
    )
    .map_err(|e| format!("{}: {e}", prompt.display()))?;

    std::fs::write(
        &launcher,
        format!(
            "#!/bin/sh\n\
             # Written by the ravelall app: the session started from the cat.\n\
             RAVELALL_ASK=1 exec claude -n ask \\\n  \
             --append-system-prompt-file {} \\\n  \
             --tools Read,Grep,Glob --allowedTools Read,Grep,Glob \\\n  \
             --add-dir {} {}\n",
            quote(&prompt.to_string_lossy()),
            quote(&dir.to_string_lossy()),
            quote(&transcripts),
        ),
    )
    .map_err(|e| format!("{}: {e}", launcher.display()))?;

    // Through the user's login shell, so that `claude` is found the same way
    // as when they type it.
    let inner = format!("exec sh {}", quote(&launcher.to_string_lossy()));
    let outer = format!("exec \"${{SHELL:-/bin/sh}}\" -lic {}", quote(&inner));
    // It runs in ~/storage/claude (the user's choice), or the folder named by
    // RAVELALL_ASK_DIR. If that folder is missing, the app's own folder, where
    // the index file is, stands in.
    let folder = std::env::var("RAVELALL_ASK_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(&home).join("storage/claude"));
    let folder = if folder.is_dir() { folder } else { dir.clone() };
    let command = format!(
        "new-window -n ask -c {} {}",
        quote(&folder.to_string_lossy()),
        quote(&outer)
    );

    let control = state.control.lock().unwrap();
    let control = control.as_ref().ok_or("control client not running")?;
    control.sender.lock().unwrap().send(&command, Reply::Ignore);
    Ok(())
}

/// Called when the app quits: stop the control client.
pub fn shutdown(app: &AppHandle) {
    let state = app.state::<ControlState>();
    if let Some(mut control) = state.control.lock().unwrap().take() {
        // Give the sessions their tmux status line back: removing the
        // session's own setting returns it to the user's global one.
        let hidden = std::mem::take(&mut control.sender.lock().unwrap().status_hidden);
        for id in hidden {
            let _ = oneshot(&["set-option", "-u", "-t", &id, "status"]);
        }
        let _ = control.child.kill();
        let _ = control.child.wait();
    }
    if let Ok(dir) = app.path().app_cache_dir() {
        for name in [index_name(), prompt_name(), launcher_name()] {
            let _ = std::fs::remove_file(dir.join(name));
        }
    }
}
