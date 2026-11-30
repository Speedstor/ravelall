//! Control client: a second tmux client in control mode, attached to the same
//! session as the PTY client. It is told about window changes, answers
//! queries and runs commands. It never receives pane output and never affects
//! window size. Like the PTY client it runs wherever the target says: on this
//! computer, or over SSH through the terminal's connection.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::target::{quote, Target};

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
    /// The machine tmux runs on; empty for this computer.
    host: String,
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
    stdin: Box<dyn Write + Send>,
    pending: VecDeque<Reply>,
    /// The terminal client's name in tmux; it stands for this app there.
    client: String,
    /// The session whose tmux status line this app turned off.
    status_hidden: Option<String>,
}

impl Sender {
    fn send(&mut self, command: &str, reply: Reply) {
        if writeln!(self.stdin, "{command}").is_ok() && self.stdin.flush().is_ok() {
            self.pending.push_back(reply);
        }
    }

    /// Turn off tmux's own status line for the session shown (`id` is
    /// `$<number>`), and give it back to a session shown before.
    fn hide_status(&mut self, id: &str) {
        if let Some(old) = self.status_hidden.take().filter(|old| old != id) {
            for command in status::show(&old, &self.client) {
                self.send(&command, Reply::Ignore);
            }
        }
        for command in status::hide(id, &self.client) {
            self.send(&command, Reply::Ignore);
        }
        self.status_hidden = Some(id.to_string());
    }
}

/// tmux's own status line. The app draws its own bar, so it turns tmux's
/// off for the session it shows (`status off` on that session; removing the
/// setting returns the session to the user's global one).
///
/// Several copies of the app can show one session (a Mac and an iPad, say),
/// and a copy can vanish without a word when its connection drops. So the
/// session keeps a list of the app clients that want the line off, in the
/// option `@ravelall_hiders` (`<client name>` for each), and a hook in tmux
/// itself takes a client off the list when it detaches or is lost. The line
/// comes back, and the hook and the list go, when the list is empty.
mod status {
    /// The hook's place among the session's `client-detached` hooks, far
    /// from any the user has.
    const HOOK: &str = "client-detached[4242]";
    const LIST: &str = "@ravelall_hiders";

    /// The list without `who`: a client's name, or a format that gives one.
    fn without(who: &str) -> String {
        format!("#{{s|<{who}>||:{LIST}}}")
    }

    /// Commands that give the line back once the list is empty.
    fn restore(id: &str) -> String {
        format!(
            "set-option -u -t '{id}' status ; set-option -u -t '{id}' {LIST} ; \
             set-hook -u -t '{id}' '{HOOK}'"
        )
    }

    /// Inside double quotes, for tmux's command parser.
    fn quoted(text: &str) -> String {
        format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
    }

    /// Commands, one per line of a control client, that turn the line off
    /// for session `id` on behalf of `client`.
    pub fn hide(id: &str, client: &str) -> Vec<String> {
        let when_detached = format!(
            "set-option -t '{id}' -F {LIST} '{}' ; if-shell -F -t '{id}' '#{{{LIST}}}' '' {}",
            without("#{hook_client}"),
            quoted(&restore(id)),
        );
        vec![
            format!("set-option -t '{id}' status off"),
            // Taken out first, so that a client is listed once.
            format!("set-option -t '{id}' -F {LIST} '{}<{client}>'", without(client)),
            format!("set-hook -t '{id}' '{HOOK}' {}", quoted(&when_detached)),
        ]
    }

    /// Commands, one per line of a control client, that take `client` off
    /// the list of session `id` and give the line back if it was the last.
    pub fn show(id: &str, client: &str) -> Vec<String> {
        vec![
            format!("set-option -t '{id}' -F {LIST} '{}'", without(client)),
            format!("if-shell -F -t '{id}' '#{{{LIST}}}' '' {}", quoted(&restore(id))),
        ]
    }

    /// The same as `show`, as the arguments of one tmux invocation.
    pub fn show_args(id: &str, client: &str) -> Vec<String> {
        let list = |text: &[&str]| text.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        let mut args = list(&["set-option", "-t", id, "-F", LIST]);
        args.push(without(client));
        args.extend(list(&[";", "if-shell", "-F", "-t", id]));
        args.push(format!("#{{{LIST}}}"));
        args.push(String::new());
        args.push(restore(id));
        args
    }
}

struct Control {
    /// Stops the control client.
    end: Box<dyn FnMut() + Send>,
    sender: Arc<Mutex<Sender>>,
    target: Target,
}

#[derive(Default)]
pub struct ControlState {
    control: Mutex<Option<Control>>,
    /// Held for the whole of a stop, so that a second caller returns only
    /// once the first has finished. The terminal's end waits on this before
    /// it drops a connection the stop still needs.
    stopping: Mutex<()>,
}

/// Run one tmux command to completion and return its output. Over SSH this
/// only works while the terminal's connection is up.
fn oneshot(target: &Target, args: &[&str]) -> Option<String> {
    target.tmux_output(args)
}

/// Find the PTY client by its process id on the machine tmux runs on.
/// Returns (client name, session id). The client takes a moment to register
/// with the server, so retry briefly.
fn find_pty_client(target: &Target, pid: u32) -> Option<(String, String)> {
    for _ in 0..50 {
        let listing = oneshot(target, &[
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
            host: String::new(),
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
pub fn start(app: AppHandle, target: Target, pty_pid: u32) {
    std::thread::spawn(move || {
        let Some((pty_client, session_id)) = find_pty_client(&target, pty_pid) else {
            eprintln!("control: PTY client {pty_pid} did not appear in tmux list-clients");
            return;
        };
        let notice = oneshot(&target, &["-V"])
            .and_then(|version| too_old(&version))
            .unwrap_or_default();
        let _ = app.emit("tmux-notice", notice);
        if let Err(e) = spawn_control(&app, target, pty_client, &session_id) {
            eprintln!("control: {e}");
        }
    });
}

/// The control client's flags and subscriptions need tmux 3.2. Returns what
/// to tell the user when `version` ("tmux 3.0a") is older; nothing when it is
/// new enough or cannot be read (a development build, say).
fn too_old(version: &str) -> Option<String> {
    let number = version.trim().strip_prefix("tmux ")?;
    let mut parts = number.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts
        .next()?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .ok()?;
    ((major, minor) < (3, 2)).then(|| format!("tmux {number} is too old for birds (needs 3.2)"))
}

fn spawn_control(
    app: &AppHandle,
    target: Target,
    pty_client: String,
    session_id: &str,
) -> Result<(), String> {
    // no-output: do not send pane output. ignore-size: this client's size
    // must not influence window size.
    let pipe = target
        .tmux_pipe(&["-C", "attach-session", "-t", session_id, "-f", "no-output,ignore-size"])
        .map_err(|e| format!("could not start control client: {e}"))?;
    let stdout = pipe.reader;
    let sender = Arc::new(Mutex::new(Sender {
        stdin: pipe.writer,
        pending: VecDeque::new(),
        client: pty_client.clone(),
        status_hidden: None,
    }));
    sender.lock().unwrap().hide_status(session_id);

    let state = app.state::<ControlState>();
    if let Some(mut old) = state.control.lock().unwrap().replace(Control {
        end: pipe.end,
        sender: sender.clone(),
        target: target.clone(),
    }) {
        (old.end)();
    }

    let app = app.clone();
    std::thread::spawn(move || {
        read_loop(app, BufReader::new(stdout), sender, target, pty_client)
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
    target: Target,
    pty_client: String,
) {
    sender
        .lock()
        .unwrap()
        .send(&format!("refresh-client -B '{SUBSCRIPTION}'"), Reply::Ignore);
    request_state(&sender);

    // Agents that end without their SessionEnd hook (killed, crashed) leave
    // their state on the pane. A watcher thread clears it once the recorded
    // process is gone. On this computer the app looks itself; over SSH it
    // has tmux look, on tmux's machine, and tmux answers with a line
    // "ravelall-gone <pane>" (handled in the loop below).
    let agents: Arc<Mutex<Vec<(String, i32)>>> = Arc::default();
    let running = Arc::new(AtomicBool::new(true));
    {
        let (agents, running, sender) = (agents.clone(), running.clone(), sender.clone());
        let remote = target.is_remote();
        std::thread::spawn(move || {
            while running.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_secs(3));
                let agents = agents.lock().unwrap().clone();
                for (pane, pid) in agents {
                    if remote {
                        sender.lock().unwrap().send(
                            &format!("run-shell 'kill -0 {pid} 2>/dev/null || echo {GONE} {pane}'"),
                            Reply::Ignore,
                        );
                    } else if !process_exists(pid) {
                        forget_agent(&sender, &pane);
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
                        state.host = target.label();
                        // The index is for the session started from the cat,
                        // which is not offered over SSH: the file would have
                        // to be on the other machine.
                        let text = session_index(&state);
                        if text != index && !target.is_remote() {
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
            // "%client-detached <client>": over SSH the terminal's connection
            // stays open for as long as this client uses it, so the app
            // would not see the terminal client leave. Stop here; that lets
            // the connection close, and the window then says it ended.
            "%client-detached" if target.is_remote() => {
                if words.next() == Some(pty_client.as_str()) {
                    break;
                }
            }
            // Printed by the watcher's run-shell on tmux's machine.
            GONE => {
                if let Some(pane) = words.next().filter(|id| is_id(id, '%')) {
                    forget_agent(&sender, pane);
                }
            }
            _ => {}
        }
    }
    running.store(false, Ordering::Relaxed);
    if target.is_remote() {
        stop_if(&app, Some(&sender));
    }
}

/// First word of the line tmux prints when an agent's process is gone.
const GONE: &str = "ravelall-gone";

/// Remove what the hooks recorded on a pane whose agent is gone.
fn forget_agent(sender: &Mutex<Sender>, pane: &str) {
    let mut sender = sender.lock().unwrap();
    for option in [
        "@ravelall_state",
        "@ravelall_pid",
        "@ravelall_transcript",
        "@ravelall_ask",
        "@ravelall_watch",
    ] {
        sender.send(&format!("set-option -p -u -t '{pane}' {option}"), Reply::Ignore);
    }
}

#[cfg(unix)]
fn process_exists(pid: i32) -> bool {
    // Signal 0 checks for existence without sending anything. A process we
    // may not signal (EPERM) still exists.
    let signalled = unsafe { libc::kill(pid, 0) == 0 };
    signalled || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(windows)]
fn process_exists(pid: i32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid as u32);
        if handle.is_null() {
            return false;
        }
        let mut code = 0u32;
        let known = GetExitCodeProcess(handle, &mut code) != 0;
        CloseHandle(handle);
        known && code == STILL_ACTIVE as u32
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

/// Open a new tmux window running a Claude Code session that knows about the
/// other sessions: it is pointed at the index file and may read their
/// transcripts. It can read and search files and nothing else.
#[tauri::command]
pub fn tmux_ask_window(app: AppHandle, state: State<'_, ControlState>) -> Result<(), String> {
    // The launcher below is a POSIX shell script, and the files it points at
    // are on this computer.
    if cfg!(not(unix)) {
        return Err("asking about the other sessions is not available on this system yet".into());
    }
    {
        let control = state.control.lock().unwrap();
        if control.as_ref().is_some_and(|c| c.target.is_remote()) {
            return Err("asking about the other sessions is not available over SSH yet".into());
        }
    }
    let dir = files_dir(&app)?;
    let home = crate::target::home_dir().ok_or("no home folder")?;
    let home = home.to_string_lossy().into_owned();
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

/// Stop the control client, if one runs: before the terminal client is
/// replaced, after a remote one ended, and when the app quits.
pub fn stop(app: &AppHandle) {
    stop_if(app, None);
}

/// Stop the control client; with `only`, just the one that owns that sender
/// (a control client that has since been replaced is left alone).
fn stop_if(app: &AppHandle, only: Option<&Arc<Mutex<Sender>>>) {
    let state = app.state::<ControlState>();
    let _stopping = state.stopping.lock().unwrap();
    let control = {
        let mut slot = state.control.lock().unwrap();
        let wanted = match (slot.as_ref(), only) {
            (Some(control), Some(sender)) => Arc::ptr_eq(&control.sender, sender),
            _ => true,
        };
        if wanted { slot.take() } else { None }
    };
    if let Some(mut control) = control {
        // Give the session its tmux status line back, unless another copy
        // of the app still shows it. Over a connection that has dropped
        // this cannot be done from here; tmux then does it itself once it
        // notices the terminal client is gone (see `status`).
        let (hidden, client) = {
            let mut sender = control.sender.lock().unwrap();
            (sender.status_hidden.take(), sender.client.clone())
        };
        if let Some(id) = hidden {
            let args = status::show_args(&id, &client);
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let _ = oneshot(&control.target, &args);
        }
        (control.end)();
    }
}

/// Called when the app quits.
pub fn shutdown(app: &AppHandle) {
    stop(app);
    if let Ok(dir) = app.path().app_cache_dir() {
        for name in [index_name(), prompt_name(), launcher_name()] {
            let _ = std::fs::remove_file(dir.join(name));
        }
    }
}
