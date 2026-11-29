//! PTY client: runs a normal tmux client in a pseudo-terminal and passes
//! bytes both ways between it and xterm.js in the webview. The client is
//! `tmux` itself, or `ssh` running tmux on another machine.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use portable_pty::{native_pty_system, ChildKiller, MasterPty, PtySize};
use serde::Serialize;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, State};

use crate::target::{valid_session, Target, PID_MARKER};

struct Pty {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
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

/// Start the terminal client. `target` says where tmux runs (default: the
/// RAVELALL_SSH host, else this computer) and `session` which session to
/// show (default: RAVELALL_SESSION, else the most recently used one).
#[tauri::command]
pub fn pty_start(
    app: AppHandle,
    state: State<'_, PtyState>,
    cols: u16,
    rows: u16,
    on_output: Channel<InvokeResponseBody>,
    target: Option<Target>,
    session: Option<String>,
) -> Result<(), String> {
    let target = target.unwrap_or_else(Target::from_env);
    target.check()?;
    let session = session
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("RAVELALL_SESSION").ok());
    if let Some(name) = &session {
        if !valid_session(name) {
            return Err(format!(
                "not a session name (letters, digits, - and _ only): {name}"
            ));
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
        let _ = old.killer.kill();
    }

    let cmd = target.terminal_command(session.as_deref())?;
    *state.target.lock().unwrap() = target.clone();
    let pair = native_pty_system()
        .openpty(pty_size(cols, rows))
        .map_err(|e| format!("openpty failed: {e}"))?;
    let mut child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|e| format!("could not start the terminal client: {e}"))?;
    // Close our copy of the slave end so the reader sees EOF when it exits.
    drop(pair.slave);

    let killer = child.clone_killer();
    // The control client needs the tmux client's process id on the machine
    // tmux runs on. Locally that is our child; a remote client reports its
    // own in the terminal output.
    let mut scan = None;
    if target.is_remote() {
        scan = Some(PidScan::default());
    } else if let Some(pid) = child.process_id() {
        crate::control::start(app.clone(), target.clone(), pid);
    }
    let mut reader = pair
        .master
        .try_clone_reader()
        .map_err(|e| format!("pty reader: {e}"))?;
    let writer = pair
        .master
        .take_writer()
        .map_err(|e| format!("pty writer: {e}"))?;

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
        let _ = child.wait();
        // The client ended. A replaced client says nothing. A local one
        // (detach, or the last session closed) quits the app; a remote one
        // leaves the window open so the user can reconnect.
        if current.load(Ordering::SeqCst) != generation {
            return;
        }
        if target.is_remote() {
            crate::control::stop(&app);
            let _ = app.emit("pty-exit", PtyExit { host: target.label() });
        } else {
            app.exit(0);
        }
    });

    *slot = Some(Pty {
        master: pair.master,
        writer,
        killer,
    });
    Ok(())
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
    pty.master
        .resize(pty_size(cols, rows))
        .map_err(|e| e.to_string())
}

/// Quit the app (from the "connection ended" panel).
#[tauri::command]
pub fn app_quit(app: AppHandle) {
    app.exit(0);
}
