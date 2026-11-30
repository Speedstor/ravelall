//! PTY client: runs a normal tmux client in a terminal and passes bytes both
//! ways between it and xterm.js in the webview. The client is `tmux` itself
//! or `ssh` running tmux on another machine, in a pseudo-terminal here; or
//! tmux in a terminal on the other machine, reached by the app's own SSH.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use serde::Serialize;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::direct::Login;
use crate::target::{quote, valid_session, Refusal, Target, Terminal, PID_MARKER};

/// What is kept of the terminal while its output is being read.
struct Pty {
    writer: Box<dyn std::io::Write + Send>,
    resize: Box<dyn Fn(u16, u16) -> Result<(), String> + Send>,
    end: Box<dyn FnMut() + Send>,
}

#[derive(Default)]
pub struct PtyState {
    pty: Mutex<Option<Pty>>,
    /// Bumped on every start, so a replaced client's reader thread knows it
    /// is stale and must not quit the app when its tmux client goes away.
    generation: Arc<AtomicU64>,
    /// Where the tmux shown now runs.
    target: Mutex<Target>,
}

impl PtyState {
    pub fn target(&self) -> Target {
        self.target.lock().unwrap().clone()
    }
}

/// Sent to the window when a remote terminal client ends: the user detached,
/// the login failed or the connection dropped.
#[derive(Clone, Serialize)]
struct PtyExit {
    host: String,
}

fn pty_size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows: rows.max(2),
        cols: cols.max(2),
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// Looks for the remote client's process id in the terminal output (see
/// `PID_MARKER`). The marker can be split across reads, so the tail of each
/// chunk is kept for the next one.
#[derive(Default)]
struct PidScan {
    tail: Vec<u8>,
}

impl PidScan {
    fn feed(&mut self, chunk: &[u8]) -> Option<u32> {
        self.tail.extend_from_slice(chunk);
        let found = self
            .tail
            .windows(PID_MARKER.len())
            .position(|w| w == PID_MARKER);
        if let Some(at) = found {
            let digits = &self.tail[at + PID_MARKER.len()..];
            if let Some(end) = digits.iter().position(|b| !b.is_ascii_digit()) {
                let pid = std::str::from_utf8(&digits[..end]).ok()?.parse().ok();
                self.tail.clear();
                return pid;
            }
            // The number is not complete yet: keep from the marker on.
            self.tail.drain(..at);
        } else {
            let keep = self.tail.len().min(PID_MARKER.len() - 1);
            self.tail.drain(..self.tail.len() - keep);
        }
        None
    }
}

/// What the window learns when the terminal has started.
#[derive(Serialize)]
pub struct Started {
    /// Where tmux runs, as chosen here when the window left it open.
    target: Target,
    /// The app's own SSH logged in with a password, so the window may offer
    /// to put the app's key on the host.
    by_password: bool,
}

/// Start the terminal client. `target` says where tmux runs (default: the
/// RAVELALL_DIRECT or RAVELALL_SSH host, else this computer) and `session`
/// which session to show (default: RAVELALL_SESSION, else the most recently
/// used one). `password` and `trust` (the fingerprint of a host key the
/// user accepted) answer an earlier refusal.
///
/// Logging in over the network takes time, so the work runs on a thread of
/// its own and the window stays responsive.
#[tauri::command]
pub async fn pty_start(
    app: AppHandle,
    cols: u16,
    rows: u16,
    on_output: Channel<InvokeResponseBody>,
    target: Option<Target>,
    session: Option<String>,
    password: Option<String>,
    trust: Option<String>,
) -> Result<Started, Refusal> {
    let (done, result) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let login = Login { password, trust };
        let _ = done.send(start(app, cols, rows, on_output, target, session, login));
    });
    result
        .await
        .unwrap_or_else(|_| Err("the terminal could not be started".into()))
}

fn start(
    app: AppHandle,
    cols: u16,
    rows: u16,
    on_output: Channel<InvokeResponseBody>,
    target: Option<Target>,
    session: Option<String>,
    login: Login,
) -> Result<Started, Refusal> {
    let holder = app.clone();
    let state = holder.state::<PtyState>();
    // RAVELALL_DIRECT is for trying the app's own SSH: at launch it wins
    // over a remembered choice. Later choices in the window are followed.
    static LAUNCH: std::sync::Once = std::sync::Once::new();
    let mut target = target;
    LAUNCH.call_once(|| {
        if crate::target::setting("RAVELALL_DIRECT").is_some() {
            target = None;
        }
    });
    let target = target.unwrap_or_else(Target::from_env);
    let session = session
        .filter(|s| !s.is_empty())
        .or_else(|| crate::target::setting("RAVELALL_SESSION"));
    if let Some(name) = &session {
        if !valid_session(name) {
            return Err(format!(
                "not a session name (letters, digits, - and _ only): {name}"
            )
            .into());
        }
    }

    let mut slot = state.pty.lock().unwrap();
    let generation = state.generation.fetch_add(1, Ordering::SeqCst) + 1;

    // A webview reload, or a change of target, calls this again. The control
    // client goes first, while its tmux can still be reached, then the old
    // terminal client. The tmux session itself lives in the tmux server and
    // is not affected.
    crate::control::stop(&app);
    if let Some(mut old) = slot.take() {
        (old.end)();
    }

    let Terminal {
        mut reader,
        writer,
        resize,
        end,
        wait,
        pid,
        by_password,
    } = target.terminal(session.as_deref(), cols, rows, &login)?;
    *state.target.lock().unwrap() = target.clone();
    let started = target.clone();

    // The control client needs the tmux client's process id on the machine
    // tmux runs on. Locally that is our child; a remote client reports its
    // own in the terminal output.
    let mut scan = None;
    if target.is_remote() {
        scan = Some(PidScan::default());
    } else if let Some(pid) = pid {
        crate::control::start(app.clone(), target.clone(), pid);
    }

    let current = state.generation.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 16 * 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if let Some(pid) = scan.as_mut().and_then(|s| s.feed(&buf[..n])) {
                        scan = None;
                        if current.load(Ordering::SeqCst) == generation {
                            crate::control::start(app.clone(), target.clone(), pid);
                        }
                    }
                    if on_output
                        .send(InvokeResponseBody::Raw(buf[..n].to_vec()))
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
        wait();
        // The client ended. A replaced client says nothing. A local one
        // (detach, or the last session closed) quits the app; a remote one
        // leaves the window open so the user can reconnect.
        if current.load(Ordering::SeqCst) != generation {
            return;
        }
        if target.is_remote() {
            crate::control::stop(&app);
            target.hang_up();
            let _ = app.emit("pty-exit", PtyExit { host: target.label() });
        } else {
            app.exit(0);
        }
    });

    *slot = Some(Pty { writer, resize, end });
    Ok(Started {
        target: started,
        by_password,
    })
}

/// Run `cmd` in a pseudo-terminal on this computer.
pub fn process_terminal(cmd: CommandBuilder, cols: u16, rows: u16) -> Result<Terminal, String> {
    let pair = native_pty_system()
        .openpty(pty_size(cols, rows))
        .map_err(|e| format!("openpty failed: {e}"))?;
    let mut child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|e| format!("could not start the terminal client: {e}"))?;
    // Close our copy of the slave end so the reader sees EOF when it exits.
    drop(pair.slave);

    let mut killer = child.clone_killer();
    let pid = child.process_id();
    let reader = pair
        .master
        .try_clone_reader()
        .map_err(|e| format!("pty reader: {e}"))?;
    let writer = pair
        .master
        .take_writer()
        .map_err(|e| format!("pty writer: {e}"))?;
    let master = pair.master;
    Ok(Terminal {
        reader,
        writer,
        resize: Box::new(move |cols, rows| {
            master
                .resize(pty_size(cols, rows))
                .map_err(|e| e.to_string())
        }),
        end: Box::new(move || {
            let _ = killer.kill();
        }),
        wait: Box::new(move || {
            let _ = child.wait();
        }),
        pid,
        by_password: false,
    })
}

#[tauri::command]
pub fn pty_write(state: State<'_, PtyState>, data: String) -> Result<(), String> {
    let mut slot = state.pty.lock().unwrap();
    let pty = slot.as_mut().ok_or("pty not started")?;
    pty.writer
        .write_all(data.as_bytes())
        .and_then(|_| pty.writer.flush())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn pty_resize(state: State<'_, PtyState>, cols: u16, rows: u16) -> Result<(), String> {
    let slot = state.pty.lock().unwrap();
    let pty = slot.as_ref().ok_or("pty not started")?;
    (pty.resize)(cols, rows)
}

/// What kind of device the app runs on.
#[derive(Serialize)]
pub struct AppInfo {
    /// A phone or tablet: it cannot run tmux or ssh, only the app's own SSH.
    mobile: bool,
}

#[tauri::command]
pub fn app_info() -> AppInfo {
    AppInfo { mobile: cfg!(mobile) }
}

/// Put the app's public key into `~/.ssh/authorized_keys` on the machine
/// shown, so that the next login needs no password. Called only after the
/// user said yes in the window. A key that is there already is not added
/// again.
#[tauri::command]
pub async fn ssh_key_install(app: AppHandle) -> Result<(), String> {
    let (done, result) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let target = app.state::<PtyState>().target();
        let work = || {
            let key = crate::direct::public_key()?;
            let file = "\"$HOME/.ssh/authorized_keys\"";
            let script = format!(
                "mkdir -p \"$HOME/.ssh\" && chmod 700 \"$HOME/.ssh\" && touch {file} && \
                 chmod 600 {file} && {{ grep -qxF {key} {file} || printf '%s\\n' {key} >> {file}; }}",
                key = quote(&key)
            );
            target.shell_output(&script, "").map(|_| ())
        };
        let _ = done.send(work());
    });
    result
        .await
        .unwrap_or_else(|_| Err("the key could not be installed".into()))
}

/// Quit the app (from the "connection ended" panel).
#[tauri::command]
pub fn app_quit(app: AppHandle) {
    app.exit(0);
}
