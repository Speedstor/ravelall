//! Where tmux runs: on this computer, or on another one reached over SSH.
//! Everything that starts a tmux process asks the target how.
//!
//! Over SSH the system `ssh` is used, so `~/.ssh/config`, agents and jump
//! hosts work as they do in a terminal. The terminal's connection is the only
//! one that logs in; it can ask for a password in the window. Every other
//! command (the control client, one-off commands) goes through that
//! connection (OpenSSH connection sharing), so nothing else ever tries to log
//! in by itself.

use std::path::PathBuf;
use std::process::{Command, Stdio};

use portable_pty::CommandBuilder;
use serde::Deserialize;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Target {
    #[default]
    Local,
    Ssh {
        host: String,
    },
}

/// The remote terminal client prints its process id in this escape sequence
/// (a private OSC number) just before it becomes tmux, so that the app can
/// find it in tmux's client list.
pub const PID_MARKER: &[u8] = b"\x1b]7770;";

/// Folders a remote login shell may leave out of PATH for a command given to
/// ssh (Homebrew on a Mac).
const REMOTE_PATH: &str = "PATH=$PATH:/opt/homebrew/bin:/usr/local/bin";

/// Quote for a POSIX shell, and for tmux's command parser, which treats
/// single quotes the same way.
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The user's home folder on this computer.
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

/// Arguments that come before the tmux subcommand.
/// RAVELALL_TMUX_SOCKET picks a separate tmux server (`tmux -L <name>`), on
/// whichever machine tmux runs.
fn server_args() -> Vec<String> {
    let mut args = vec!["-u".to_string()];
    if let Ok(socket) = std::env::var("RAVELALL_TMUX_SOCKET") {
        args.push("-L".into());
        args.push(socket);
    }
    args
}

/// A GUI launch (Finder, Dock) gets a bare PATH without Homebrew, so look in
/// the usual install locations as well.
fn find_program(name: &str, extra: &[&str]) -> Option<PathBuf> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(extra.iter().map(PathBuf::from))
        .map(|dir| dir.join(&file))
        .find(|p| p.is_file())
}

fn tmux_bin() -> Result<PathBuf, String> {
    find_program("tmux", &["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"])
        .ok_or_else(|| "tmux not found on PATH or in /opt/homebrew/bin, /usr/local/bin".to_string())
}

fn ssh_bin() -> Result<PathBuf, String> {
    find_program("ssh", &["/usr/bin"]).ok_or_else(|| "ssh not found on PATH".to_string())
}

/// A host as given to ssh: a name from `~/.ssh/config`, `user@host`, or
/// `ssh://user@host:port`. It must not look like an option to ssh.
pub fn valid_host(host: &str) -> bool {
    let first_ok = host.chars().next().is_some_and(|c| c.is_ascii_alphanumeric());
    first_ok
        && host.len() <= 255
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-@:/[]".contains(c))
}

/// A tmux session name the app is willing to pass along.
pub fn valid_session(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The socket through which other ssh processes share the terminal's
/// connection. Unix socket paths are short, so it lives in /tmp, in a folder
/// only this user can open. ssh replaces %C with a hash of the destination.
#[cfg(unix)]
fn control_path() -> Option<String> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let uid = unsafe { libc::getuid() };
    let dir = PathBuf::from(format!("/tmp/ravelall-{uid}"));
    let _ = std::fs::DirBuilder::new().mode(0o700).create(&dir);
    // Use it only if it is ours and closed to others.
    let meta = std::fs::symlink_metadata(&dir).ok()?;
    let safe = meta.is_dir() && meta.uid() == uid && meta.permissions().mode() & 0o077 == 0;
    safe.then(|| format!("{}/%C", dir.display()))
}

/// Windows' OpenSSH has no connection sharing.
#[cfg(not(unix))]
fn control_path() -> Option<String> {
    None
}

/// What an ssh process is for.
enum Role {
    /// The connection in the terminal: it logs in, and shares the connection.
    Terminal,
    /// A command through the terminal's connection. Never logs in by itself.
    Through,
}

/// ssh's own arguments, up to and including the host.
fn ssh_args(host: &str, role: Role) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    // RAVELALL_SSH_ARGS: extra arguments, split at spaces (for example
    // `-F /path/to/config`).
    if let Ok(extra) = std::env::var("RAVELALL_SSH_ARGS") {
        args.extend(extra.split_whitespace().map(String::from));
    }
    let mut option = |text: String| {
        args.push("-o".into());
        args.push(text);
    };
    if let Some(path) = control_path() {
        option(format!("ControlPath={path}"));
    }
    match role {
        Role::Terminal => {
            option("ControlMaster=auto".into());
            option("ControlPersist=no".into());
            // Notice a dead connection within about 45 seconds.
            option("ServerAliveInterval=15".into());
            option("ServerAliveCountMax=3".into());
            args.push("-t".into());
        }
        Role::Through => {
            option("ControlMaster=no".into());
            option("BatchMode=yes".into());
            option("ConnectTimeout=5".into());
            args.push("-T".into());
        }
    }
    args.push(host.to_string());
    args.push("--".into());
    args
}

impl Target {
    /// Read from the environment: RAVELALL_SSH names a host.
    pub fn from_env() -> Target {
        match std::env::var("RAVELALL_SSH") {
            Ok(host) if !host.is_empty() => Target::Ssh { host },
            _ => Target::Local,
        }
    }

    pub fn check(&self) -> Result<(), String> {
        match self {
            Target::Ssh { host } if !valid_host(host) => Err(format!("not a host name: {host}")),
            _ => Ok(()),
        }
    }

    pub fn is_remote(&self) -> bool {
        matches!(self, Target::Ssh { .. })
    }

    /// Name shown in the bar: empty for this computer.
    pub fn label(&self) -> String {
        match self {
            Target::Local => String::new(),
            Target::Ssh { host } => host.clone(),
        }
    }

    /// True when commands can reach tmux right now. Over SSH that means the
    /// terminal's connection is up; asking does not touch the network.
    pub fn reachable(&self) -> bool {
        let Target::Ssh { host } = self else {
            return true;
        };
        let Ok(ssh) = ssh_bin() else { return false };
        let mut args = ssh_args(host, Role::Through);
        args.pop(); // the "--"
        Command::new(ssh)
            .args(["-O", "check"])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    /// A process that runs `tmux <args>` on the target. Not for the terminal
    /// client; see `terminal_command`.
    pub fn tmux_command(&self, args: &[&str]) -> Result<Command, String> {
        let server = server_args();
        let all = server.iter().map(String::as_str).chain(args.iter().copied());
        match self {
            Target::Local => {
                let mut cmd = Command::new(tmux_bin()?);
                cmd.args(all);
                // If the app itself was started from inside tmux, these would
                // make a client refuse to start.
                cmd.env_remove("TMUX");
                cmd.env_remove("TMUX_PANE");
                Ok(cmd)
            }
            Target::Ssh { host } => {
                self.check()?;
                let mut cmd = Command::new(ssh_bin()?);
                cmd.args(ssh_args(host, Role::Through));
                // ssh joins what follows with spaces and gives it to the
                // remote login shell, so each piece is quoted.
                cmd.args(["sh", "-c"]);
                cmd.arg(quote(&format!("{REMOTE_PATH} exec tmux \"$@\"")));
                cmd.arg("tmux");
                cmd.args(all.map(quote));
                Ok(cmd)
            }
        }
    }

    /// A process that runs a POSIX shell script on the target. Over SSH it
    /// goes through the terminal's connection, like `tmux_command`.
    pub fn shell_command(&self, script: &str) -> Result<Command, String> {
        match self {
            Target::Local => {
                let mut cmd = Command::new("sh");
                cmd.args(["-c", script]);
                Ok(cmd)
            }
            Target::Ssh { host } => {
                self.check()?;
                let mut cmd = Command::new(ssh_bin()?);
                cmd.args(ssh_args(host, Role::Through));
                cmd.args(["sh", "-c"]);
                cmd.arg(quote(script));
                Ok(cmd)
            }
        }
    }

    /// The tmux client that runs in the app's pseudo-terminal. `session`
    /// names a session (created if missing); without it the client attaches
    /// to the most recently used session, or creates "main" when the server
    /// has none.
    pub fn terminal_command(&self, session: Option<&str>) -> Result<CommandBuilder, String> {
        let server = server_args();
        match self {
            Target::Local => {
                let tmux = tmux_bin()?;
                let mut cmd = CommandBuilder::new(&tmux);
                cmd.args(&server);
                match session {
                    Some(name) => cmd.args(["new-session", "-A", "-s", name]),
                    None => {
                        let has_sessions = self
                            .tmux_command(&["list-sessions"])?
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status()
                            .map(|s| s.success())
                            .unwrap_or(false);
                        if has_sessions {
                            cmd.arg("attach-session");
                        } else {
                            cmd.args(["new-session", "-s", "main"]);
                        }
                    }
                }
                cmd.env_remove("TMUX");
                cmd.env_remove("TMUX_PANE");
                cmd.env("TERM", "xterm-256color");
                cmd.env("COLORTERM", "truecolor");
                if let Some(home) = home_dir() {
                    cmd.cwd(home);
                }
                Ok(cmd)
            }
            Target::Ssh { host } => {
                self.check()?;
                let tmux = std::iter::once("tmux".to_string())
                    .chain(server.iter().map(|a| quote(a)))
                    .collect::<Vec<_>>()
                    .join(" ");
                let attach = match session {
                    Some(name) => format!("exec {tmux} new-session -A -s {}", quote(name)),
                    None => format!(
                        "if {tmux} list-sessions >/dev/null 2>&1; \
                         then exec {tmux} attach-session; \
                         else exec {tmux} new-session -s main; fi"
                    ),
                };
                // COLORTERM does not travel over ssh. The process id is
                // printed for the app (see PID_MARKER); `exec` keeps it.
                let script = format!(
                    "{REMOTE_PATH}; export COLORTERM=truecolor; \
                     printf '\\033]7770;%s\\007' \"$$\"; {attach}"
                );
                let mut cmd = CommandBuilder::new(ssh_bin()?);
                cmd.args(ssh_args(host, Role::Terminal));
                cmd.args(["sh", "-c"]);
                cmd.arg(quote(&script));
                cmd.env("TERM", "xterm-256color");
                if let Some(home) = home_dir() {
                    cmd.cwd(home);
                }
                Ok(cmd)
            }
        }
    }
}

/// Hosts named in `~/.ssh/config`, for the picker. Patterns are left out.
#[tauri::command]
pub fn ssh_hosts() -> Vec<String> {
    let Some(home) = home_dir() else {
        return Vec::new();
    };
    let text = std::fs::read_to_string(home.join(".ssh").join("config")).unwrap_or_default();
    let mut hosts: Vec<String> = Vec::new();
    for line in text.lines() {
        let mut words = line.split(|c: char| c.is_whitespace() || c == '=').filter(|w| !w.is_empty());
        if !words.next().is_some_and(|w| w.eq_ignore_ascii_case("host")) {
            continue;
        }
        for host in words {
            if valid_host(host) && !hosts.iter().any(|h| h == host) {
                hosts.push(host.to_string());
            }
        }
    }
    hosts
}
