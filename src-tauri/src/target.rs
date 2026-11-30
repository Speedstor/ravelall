//! Where tmux runs: on this computer, or on another one reached over SSH.
//! Everything that starts a tmux process asks the target how.
//!
//! Over SSH the system `ssh` is used, so `~/.ssh/config`, agents and jump
//! hosts work as they do in a terminal. The terminal's connection is the only
//! one that logs in; it can ask for a password in the window. Every other
//! command (the control client, one-off commands) goes through that
//! connection (OpenSSH connection sharing), so nothing else ever tries to log
//! in by itself.
//!
//! A third kind, `Direct`, is SSH from inside the app (`direct.rs`), for
//! where the app cannot start programs. The rest of the app does not start
//! processes itself: it asks the target for a terminal, a pipe or a
//! command's output.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use portable_pty::CommandBuilder;
use serde::{Deserialize, Serialize};

use crate::direct::{Address, Login};

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Target {
    #[default]
    Local,
    Ssh {
        host: String,
    },
    /// SSH from inside the app.
    Direct {
        user: String,
        host: String,
        #[serde(default = "default_port")]
        port: u16,
    },
}

fn default_port() -> u16 {
    22
}

/// Why the terminal did not start. Most are a question the window puts to
/// the user before trying again.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Refusal {
    /// Something went wrong; `text` says what.
    Message { text: String },
    /// No machine is chosen, and this device cannot run tmux itself.
    NoHost,
    /// The host's key is new, or not the one recorded (`changed`). It is
    /// trusted only when the user says so.
    HostKey {
        host: String,
        fingerprint: String,
        changed: bool,
    },
    /// The host did not take the app's key. `password` says whether it
    /// would take a password, `wrong` that one was given and refused.
    Login {
        host: String,
        password: bool,
        wrong: bool,
        public_key: String,
    },
}

impl From<String> for Refusal {
    fn from(text: String) -> Refusal {
        Refusal::Message { text }
    }
}

impl From<&str> for Refusal {
    fn from(text: &str) -> Refusal {
        Refusal::Message { text: text.to_string() }
    }
}

/// A command running on the target, with its input and output.
pub struct Pipe {
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    /// Stops the command.
    pub end: Box<dyn FnMut() + Send>,
}

/// The tmux client the window shows, running in a terminal on the target.
pub struct Terminal {
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    /// Tell the terminal its new size in columns and rows.
    pub resize: Box<dyn Fn(u16, u16) -> Result<(), String> + Send>,
    /// Stops the client.
    pub end: Box<dyn FnMut() + Send>,
    /// Called once the output has ended, to collect the finished process.
    /// True when the connection to the other machine was lost, false when
    /// the client ended by itself (detached, or its session closed).
    pub wait: Box<dyn FnOnce() -> bool + Send>,
    /// The client's process id, when it runs on this computer.
    pub pid: Option<u32>,
}

/// The remote terminal client prints its process id in this escape sequence
/// (a private OSC number) just before it becomes tmux, so that the app can
/// find it in tmux's client list.
pub const PID_MARKER: &[u8] = b"\x1b]7770;";

/// Folders a remote login shell may leave out of PATH for a command given to
/// ssh (Homebrew on a Mac).
const REMOTE_PATH: &str = "PATH=$PATH:/opt/homebrew/bin:/usr/local/bin";

/// A RAVELALL_… setting. It is read from the environment. An app on a phone
/// or tablet is not started from a shell, so a debug build there falls back
/// to the file `src-tauri/dev-settings.env` as it was when the app was
/// compiled (see `build.rs`); that is how a simulator build is pointed at a
/// test server.
pub fn setting(name: &str) -> Option<String> {
    if let Ok(value) = std::env::var(name) {
        return Some(value);
    }
    if cfg!(all(mobile, debug_assertions)) {
        let built = match name {
            "RAVELALL_DIRECT" => option_env!("RAVELALL_DIRECT"),
            "RAVELALL_SSH_KEY" => option_env!("RAVELALL_SSH_KEY"),
            "RAVELALL_TMUX_SOCKET" => option_env!("RAVELALL_TMUX_SOCKET"),
            "RAVELALL_SESSION" => option_env!("RAVELALL_SESSION"),
            _ => None,
        };
        return built.map(String::from);
    }
    None
}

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

/// Arguments that come before the tmux subcommand. `socket` picks a
/// separate tmux server (`tmux -L <name>`).
fn server_args(socket: Option<String>) -> Vec<String> {
    let mut args = vec!["-u".to_string()];
    if let Some(socket) = socket {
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

/// A login name the app is willing to pass along.
fn valid_user(user: &str) -> bool {
    !user.is_empty()
        && user.len() <= 64
        && user
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// The line that runs `tmux <args>` on another machine. The login shell
/// there reads it, so each piece is quoted.
fn remote_tmux_line(server: &[String], args: &[&str]) -> String {
    let mut line = format!("sh -c {} tmux", quote(&format!("{REMOTE_PATH} exec tmux \"$@\"")));
    for arg in server.iter().map(String::as_str).chain(args.iter().copied()) {
        line.push(' ');
        line.push_str(&quote(arg));
    }
    line
}

/// The line that runs a POSIX shell script on another machine.
fn remote_shell_line(script: &str) -> String {
    format!("sh -c {}", quote(script))
}

/// The line that runs the terminal's tmux client on another machine.
fn remote_terminal_line(server: &[String], session: Option<&str>) -> String {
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
    // COLORTERM does not travel over ssh. The process id is printed for the
    // app (see PID_MARKER); `exec` keeps it.
    remote_shell_line(&format!(
        "{REMOTE_PATH}; export COLORTERM=truecolor; \
         printf '\\033]7770;%s\\007' \"$$\"; {attach}"
    ))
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
    /// Read from the environment: RAVELALL_SSH names a host for the system
    /// ssh, RAVELALL_DIRECT a `user@host` or `user@host:port` for the app's
    /// own SSH.
    pub fn from_env() -> Target {
        if let Some(target) = setting("RAVELALL_DIRECT").and_then(|t| direct_from(&t)) {
            return target;
        }
        match std::env::var("RAVELALL_SSH") {
            Ok(host) if !host.is_empty() => Target::Ssh { host },
            _ => Target::Local,
        }
    }

    pub fn check(&self) -> Result<(), String> {
        // A phone or tablet cannot start tmux or ssh. The simulator could,
        // on the Mac it runs on, and would then show that Mac's own tmux.
        if cfg!(mobile) && !matches!(self, Target::Direct { .. }) {
            return Err("this device cannot run tmux itself: pick a host to connect to".into());
        }
        match self {
            Target::Ssh { host } if !valid_host(host) => Err(format!("not a host name: {host}")),
            Target::Direct { host, .. } if !valid_host(host) => {
                Err(format!("not a host name: {host}"))
            }
            Target::Direct { user, .. } if !valid_user(user) => {
                Err(format!("not a login name: {user}"))
            }
            _ => Ok(()),
        }
    }

    pub fn is_remote(&self) -> bool {
        !matches!(self, Target::Local)
    }

    /// Name shown in the bar: empty for this computer.
    pub fn label(&self) -> String {
        match self {
            Target::Local => String::new(),
            Target::Ssh { host } => host.clone(),
            Target::Direct { user, host, port: 22 } => format!("{user}@{host}"),
            Target::Direct { user, host, port } => format!("{user}@{host}:{port}"),
        }
    }

    /// A setting that says which tmux to show: RAVELALL_TMUX_SOCKET or
    /// RAVELALL_SESSION. From the environment it applies on whichever
    /// machine tmux runs. The test settings compiled into a phone or tablet
    /// build describe the test machine only (the one RAVELALL_DIRECT names
    /// there); a machine the user picks shows its own tmux.
    pub fn tmux_setting(&self, name: &str) -> Option<String> {
        if let Ok(value) = std::env::var(name) {
            return Some(value);
        }
        let test = setting("RAVELALL_DIRECT").and_then(|text| direct_from(&text));
        (test.as_ref() == Some(self)).then(|| setting(name)).flatten()
    }

    fn server(&self) -> Vec<String> {
        server_args(self.tmux_setting("RAVELALL_TMUX_SOCKET"))
    }

    /// Where the app's own SSH logs in.
    fn address(&self) -> Option<Address> {
        match self {
            Target::Direct { user, host, port } => Some(Address {
                user: user.clone(),
                host: host.clone(),
                port: *port,
            }),
            _ => None,
        }
    }

    /// Drop the connection the app's own SSH holds to this target.
    pub fn hang_up(&self) {
        if let Some(address) = self.address() {
            crate::direct::hang_up(&address);
        }
    }

    /// True when commands can reach tmux right now. Over SSH that means the
    /// terminal's connection is up; asking does not touch the network.
    pub fn reachable(&self) -> bool {
        if let Some(address) = self.address() {
            return crate::direct::connected(&address);
        }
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
    fn tmux_command(&self, args: &[&str]) -> Result<Command, String> {
        match self {
            Target::Local => {
                let mut cmd = Command::new(tmux_bin()?);
                cmd.args(self.server());
                cmd.args(args);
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
                cmd.arg(remote_tmux_line(&self.server(), args));
                Ok(cmd)
            }
            Target::Direct { .. } => Err("the app's own SSH starts no process".into()),
        }
    }

    /// A process that runs a POSIX shell script on the target. Over SSH it
    /// goes through the terminal's connection, like `tmux_command`.
    fn shell_command(&self, script: &str) -> Result<Command, String> {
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
                cmd.arg(remote_shell_line(script));
                Ok(cmd)
            }
            Target::Direct { .. } => Err("the app's own SSH starts no process".into()),
        }
    }

    /// Run one tmux command to completion and return its output. Over SSH
    /// this only works while the terminal's connection is up.
    pub fn tmux_output(&self, args: &[&str]) -> Option<String> {
        if !self.reachable() {
            return None;
        }
        if let Some(address) = self.address() {
            let out = crate::direct::run(&address, &remote_tmux_line(&self.server(), args), "").ok()?;
            return out.success.then_some(out.stdout);
        }
        let out = self
            .tmux_command(args)
            .ok()?
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Run a POSIX shell script on the target, with `input` on its stdin,
    /// and return what it printed.
    pub fn shell_output(&self, script: &str, input: &str) -> Result<String, String> {
        if let Some(address) = self.address() {
            let out = crate::direct::run(&address, &remote_shell_line(script), input)?;
            return if out.success {
                Ok(out.stdout)
            } else {
                Err(out.stderr.trim().to_string())
            };
        }
        let mut child = self
            .shell_command(script)?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(input.as_bytes());
        }
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Start `tmux <args>` on the target and keep its input and output
    /// open, for the control client.
    pub fn tmux_pipe(&self, args: &[&str]) -> Result<Pipe, String> {
        if let Some(address) = self.address() {
            return crate::direct::pipe(&address, &remote_tmux_line(&self.server(), args));
        }
        let mut child = self
            .tmux_command(args)?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let stdin = child.stdin.take().ok_or("no stdin")?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        Ok(Pipe {
            reader: Box::new(stdout),
            writer: Box::new(stdin),
            end: Box::new(move || {
                let _ = child.kill();
                let _ = child.wait();
            }),
        })
    }

    /// The tmux client the window shows. `session` names a session (created
    /// if missing); without it the client attaches to the most recently
    /// used session, or creates "main" when the server has none.
    /// `login` matters only to the app's own SSH.
    pub fn terminal(
        &self,
        session: Option<&str>,
        cols: u16,
        rows: u16,
        login: &Login,
    ) -> Result<Terminal, Refusal> {
        // A phone or tablet cannot start tmux or ssh. The simulator could,
        // on the Mac it runs on, and would then show that Mac's own tmux.
        if cfg!(mobile) && self.address().is_none() {
            return Err(Refusal::NoHost);
        }
        self.check()?;
        match self.address() {
            Some(address) => crate::direct::terminal(
                &address,
                &remote_terminal_line(&self.server(), session),
                cols,
                rows,
                login,
            ),
            None => Ok(crate::pty::process_terminal(
                self.terminal_command(session)?,
                cols,
                rows,
            )?),
        }
    }

    /// The process for `terminal`, to run in a pseudo-terminal.
    fn terminal_command(&self, session: Option<&str>) -> Result<CommandBuilder, String> {
        let server = self.server();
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
                let mut cmd = CommandBuilder::new(ssh_bin()?);
                cmd.args(ssh_args(host, Role::Terminal));
                cmd.arg(remote_terminal_line(&server, session));
                cmd.env("TERM", "xterm-256color");
                if let Some(home) = home_dir() {
                    cmd.cwd(home);
                }
                Ok(cmd)
            }
            Target::Direct { .. } => Err("the app's own SSH starts no process".into()),
        }
    }
}

/// `user@host` or `user@host:port`, for the app's own SSH.
fn direct_from(text: &str) -> Option<Target> {
    let (user, rest) = text.split_once('@')?;
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) => (host, port.parse().ok()?),
        None => (rest, 22),
    };
    Some(Target::Direct {
        user: user.to_string(),
        host: host.to_string(),
        port,
    })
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
