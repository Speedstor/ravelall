//! PTY client: runs a normal tmux client in a pseudo-terminal and passes
//! bytes both ways between it and xterm.js in the webview.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, State};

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
}

/// A GUI launch (Finder, Dock) gets a bare PATH without Homebrew, so look in
/// the usual install locations as well.
pub(crate) fn tmux_bin() -> Result<PathBuf, String> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(
            ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"]
                .into_iter()
                .map(PathBuf::from),
        )
        .map(|dir| dir.join("tmux"))
        .find(|p| p.is_file())
        .ok_or_else(|| "tmux not found on PATH or in /opt/homebrew/bin, /usr/local/bin".to_string())
}

/// Arguments that come before the tmux subcommand.
/// RAVELALL_TMUX_SOCKET picks a separate tmux server (`tmux -L <name>`).
pub(crate) fn server_args() -> Vec<String> {
    let mut args = vec!["-u".to_string()];
    if let Ok(socket) = std::env::var("RAVELALL_TMUX_SOCKET") {
        args.push("-L".into());
        args.push(socket);
    }
    args
}

/// Which session to show. RAVELALL_SESSION names one (created if missing).
/// Otherwise attach to the most recently used session, or create "main" when
/// the server has none.
fn session_args(tmux: &PathBuf) -> Vec<String> {
    if let Ok(name) = std::env::var("RAVELALL_SESSION") {
        return vec!["new-session".into(), "-A".into(), "-s".into(), name];
    }
    let has_sessions = Command::new(tmux)
        .args(server_args())
        .arg("list-sessions")
        .env_remove("TMUX")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if has_sessions {
        vec!["attach-session".into()]
    } else {
        vec!["new-session".into(), "-s".into(), "main".into()]
    }
}

fn pty_size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows: rows.max(2),
        cols: cols.max(2),
        pixel_width: 0,
        pixel_height: 0,
    }
}

#[tauri::command]
pub fn pty_start(
    app: AppHandle,
    state: State<'_, PtyState>,
    cols: u16,
    rows: u16,
    on_output: Channel<InvokeResponseBody>,
) -> Result<(), String> {
    let mut slot = state.pty.lock().unwrap();
    let generation = state.generation.fetch_add(1, Ordering::SeqCst) + 1;

    // A webview reload calls this again. Drop the old client; the tmux
    // session itself lives in the tmux server and is not affected.
    if let Some(mut old) = slot.take() {
        let _ = old.killer.kill();
    }

    let tmux = tmux_bin()?;
    let pair = native_pty_system()
        .openpty(pty_size(cols, rows))
        .map_err(|e| format!("openpty failed: {e}"))?;

    let mut cmd = CommandBuilder::new(&tmux);
    cmd.args(server_args());
    cmd.args(session_args(&tmux));
    // If the app itself was started from inside tmux, these would make the
    // client refuse to start ("sessions should be nested with care").
    cmd.env_remove("TMUX");
    cmd.env_remove("TMUX_PANE");
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    if let Some(home) = std::env::var_os("HOME") {
        cmd.cwd(home);
    }

    let mut child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|e| format!("could not start tmux: {e}"))?;
    // Close our copy of the slave end so the reader sees EOF when tmux exits.
    drop(pair.slave);

    let killer = child.clone_killer();
    if let Some(pid) = child.process_id() {
        crate::control::start(app.clone(), pid);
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
        // The tmux client ended (detach, or the last session closed).
        // Quit, unless this client was replaced by a newer one.
        if current.load(Ordering::SeqCst) == generation {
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
