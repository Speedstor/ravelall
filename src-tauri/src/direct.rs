//! SSH from inside the app, without the system `ssh`. This is the only way
//! to reach tmux where the app cannot start programs (iPadOS); on a desktop
//! it is a second way beside `Target::Ssh`.
//!
//! One connection per target carries everything: the terminal, the control
//! client and one-off commands each get a channel of their own. The
//! connection is made when the terminal starts and dropped when it ends.
//!
//! The SSH library is asynchronous and the rest of the app is not, so this
//! module keeps a small runtime of its own and hands out ordinary blocking
//! readers and writers. Its functions must not be called from inside an
//! asynchronous task.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::Duration;

use russh::client::{self, Handle, Msg};
use russh::client::{AuthResult, KeyboardInteractiveAuthResponse};
use russh::keys::ssh_key::LineEnding;
use russh::keys::{
    decode_secret_key, load_secret_key, Algorithm, HashAlg, PrivateKey, PrivateKeyWithHashAlg,
    PublicKeyOrCertificate,
};
use russh::{Channel, ChannelMsg, Disconnect, MethodKind};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use crate::target::{Pipe, Refusal, Terminal};

static RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("ravelall-ssh")
        .enable_all()
        .build()
        .expect("could not start the SSH runtime")
});

/// Where the keys of known hosts are kept (a folder of the app's own).
static STORE: OnceLock<PathBuf> = OnceLock::new();

/// Called once at launch.
pub fn set_store(dir: PathBuf) {
    let _ = STORE.set(dir);
}

/// The machine to log in to.
#[derive(Clone, Debug, PartialEq)]
pub struct Address {
    pub user: String,
    pub host: String,
    pub port: u16,
}

impl Address {
    /// The machine, as known hosts are filed.
    fn name(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    /// The login, as the user reads it.
    fn label(&self) -> String {
        match self.port {
            22 => format!("{}@{}", self.user, self.host),
            port => format!("{}@{}:{port}", self.user, self.host),
        }
    }
}

/// What the user gave towards a login, beyond the app's own key.
#[derive(Default)]
pub struct Login {
    pub password: Option<String>,
    /// The fingerprint of a host key the user said to trust.
    pub trust: Option<String>,
}

struct Link {
    address: Address,
    handle: Arc<Handle<Client>>,
}

/// The connection in use. There is at most one: the app shows one tmux.
static LINK: Mutex<Option<Link>> = Mutex::new(None);

struct Client {
    name: String,
    /// The fingerprint the user said to trust, if any.
    trust: Option<String>,
    /// Why the host's key was refused, to pass on to the user.
    refused: Arc<Mutex<Option<Refusal>>>,
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let verdict = match server_public_key {
            PublicKeyOrCertificate::PublicKey { key, .. } => match key.to_openssh() {
                Ok(text) => check_host_key(
                    &self.name,
                    &text,
                    &key.fingerprint(HashAlg::Sha256).to_string(),
                    self.trust.as_deref(),
                ),
                Err(e) => Err(format!("could not read the host's key: {e}").into()),
            },
            PublicKeyOrCertificate::Certificate(_) => {
                Err("the host identifies itself with a certificate, which is not supported".into())
            }
        };
        match verdict {
            Ok(()) => Ok(true),
            Err(why) => {
                *self.refused.lock().unwrap() = Some(why);
                Ok(false)
            }
        }
    }
}

fn known_hosts_file() -> Result<PathBuf, String> {
    let dir = STORE.get().ok_or("no folder for known hosts")?;
    Ok(dir.join("known-hosts.json"))
}

/// A host whose recorded key matches is accepted. A new host, or one whose
/// key has changed, is accepted and recorded only when the user said to
/// trust exactly this key (`trust` is its fingerprint); otherwise the answer
/// is a question for the user.
fn check_host_key(
    name: &str,
    key: &str,
    fingerprint: &str,
    trust: Option<&str>,
) -> Result<(), Refusal> {
    let file = known_hosts_file()?;
    let mut known: BTreeMap<String, String> = std::fs::read_to_string(&file)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let recorded = known.get(name);
    if recorded.is_some_and(|recorded| recorded == key) {
        return Ok(());
    }
    if trust != Some(fingerprint) {
        return Err(Refusal::HostKey {
            host: name.to_string(),
            fingerprint: fingerprint.to_string(),
            changed: recorded.is_some(),
        });
    }
    known.insert(name.to_string(), key.to_string());
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let text = serde_json::to_string_pretty(&known).map_err(|e| e.to_string())?;
    std::fs::write(&file, text + "\n").map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(())
}

/// The app's own key is kept in the Keychain on an iPad or iPhone.
#[cfg(target_os = "ios")]
mod key_store {
    use security_framework::passwords::{get_generic_password, set_generic_password};

    const SERVICE: &str = "dev.ravelall.app";
    const ACCOUNT: &str = "ssh-key";
    /// errSecItemNotFound
    const NOT_FOUND: i32 = -25300;

    pub fn read() -> Result<Option<String>, String> {
        match get_generic_password(SERVICE, ACCOUNT) {
            Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(e) => Err(format!("could not read the key from the Keychain: {e}")),
        }
    }

    pub fn write(text: &str) -> Result<(), String> {
        set_generic_password(SERVICE, ACCOUNT, text.as_bytes())
            .map_err(|e| format!("could not keep the key in the Keychain: {e}"))
    }
}

/// Elsewhere it is a file only the user can read, in the app's config
/// folder, as ssh keeps its own keys.
#[cfg(not(target_os = "ios"))]
mod key_store {
    use std::io::Write;

    fn file() -> Result<std::path::PathBuf, String> {
        Ok(super::STORE.get().ok_or("no folder for the key")?.join("ssh-key"))
    }

    pub fn read() -> Result<Option<String>, String> {
        let file = file()?;
        match std::fs::read_to_string(&file) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", file.display())),
        }
    }

    pub fn write(text: &str) -> Result<(), String> {
        let file = file()?;
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options
            .open(&file)
            .and_then(|mut f| f.write_all(text.as_bytes()))
            .map_err(|e| format!("{}: {e}", file.display()))
    }
}

/// The key this copy of the app logs in with. It is made the first time it
/// is needed and never leaves the device; the user puts its public half on
/// the machines they connect to.
fn device_key() -> Result<PrivateKey, String> {
    static MAKING: Mutex<()> = Mutex::new(());
    let _making = MAKING.lock().unwrap();
    if let Some(text) = key_store::read()? {
        return decode_secret_key(&text, None).map_err(|e| format!("the app's key: {e}"));
    }
    let mut key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)
        .map_err(|e| format!("could not make a key: {e}"))?;
    key.set_comment("ravelall");
    let text = key
        .to_openssh(LineEnding::LF)
        .map_err(|e| format!("could not make a key: {e}"))?;
    key_store::write(&text)?;
    Ok(key)
}

/// The public half of the app's key, as a line for `authorized_keys`.
pub fn public_key() -> Result<String, String> {
    device_key()?
        .public_key()
        .to_openssh()
        .map_err(|e| e.to_string())
}

fn text(e: impl std::fmt::Display) -> Refusal {
    e.to_string().into()
}

/// Log in: with the app's own key, and when the host does not take it, with
/// the password the user gave. The second value is true when it was the
/// password that got in. RAVELALL_SSH_KEY names a private key file to try
/// first (for tests).
async fn connect(address: &Address, login: &Login) -> Result<(Handle<Client>, bool), Refusal> {
    let mut keys = Vec::new();
    if let Some(path) = crate::target::setting("RAVELALL_SSH_KEY") {
        keys.push(load_secret_key(&path, None).map_err(|e| format!("{path}: {e}"))?);
    }
    let own = device_key()?;
    let public_key = own.public_key().to_openssh().map_err(text)?;
    keys.push(own);

    let config = Arc::new(client::Config {
        // Notice a dead connection within about 45 seconds.
        keepalive_interval: Some(Duration::from_secs(15)),
        keepalive_max: 3,
        nodelay: true,
        ..Default::default()
    });
    let refused = Arc::new(Mutex::new(None));
    let handler = Client {
        name: address.name(),
        trust: login.trust.clone(),
        refused: refused.clone(),
    };
    let connecting = client::connect(config, (address.host.as_str(), address.port), handler);
    let mut handle = match tokio::time::timeout(Duration::from_secs(10), connecting).await {
        Err(_) => return Err(format!("{} did not answer", address.name()).into()),
        Ok(Err(e)) => {
            let why = refused.lock().unwrap().take();
            return Err(why.unwrap_or_else(|| format!("{}: {e}", address.name()).into()));
        }
        Ok(Ok(handle)) => handle,
    };

    let user = address.user.as_str();
    let hash = handle.best_supported_rsa_hash().await.map_err(text)?.flatten();
    // What the host says it would still take, after the last refusal.
    let mut offered = Vec::new();
    for key in keys {
        let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
        match handle.authenticate_publickey(user, key).await.map_err(text)? {
            AuthResult::Success => return Ok((handle, false)),
            AuthResult::Failure { remaining_methods, .. } => offered = remaining_methods.to_vec(),
        }
    }
    let takes_password = offered.contains(&MethodKind::Password);
    // Some hosts ask for the password as a question instead.
    let asks = offered.contains(&MethodKind::KeyboardInteractive);

    if let Some(password) = &login.password {
        if takes_password {
            let result = handle
                .authenticate_password(user, password)
                .await
                .map_err(text)?;
            if result.success() {
                return Ok((handle, true));
            }
        }
        if asks {
            let mut reply = handle
                .authenticate_keyboard_interactive_start(user, None::<String>)
                .await
                .map_err(text)?;
            for _ in 0..4 {
                match reply {
                    KeyboardInteractiveAuthResponse::Success => return Ok((handle, true)),
                    KeyboardInteractiveAuthResponse::Failure { .. } => break,
                    KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                        let answers = prompts.iter().map(|_| password.clone()).collect();
                        reply = handle
                            .authenticate_keyboard_interactive_respond(answers)
                            .await
                            .map_err(text)?;
                    }
                }
            }
        }
    }
    Err(Refusal::Login {
        host: address.label(),
        password: takes_password || asks,
        wrong: login.password.is_some(),
        public_key,
    })
}

/// The connection to `address`, when it is up.
fn link(address: &Address) -> Option<Arc<Handle<Client>>> {
    let slot = LINK.lock().unwrap();
    let link = slot.as_ref()?;
    (link.address == *address && !link.handle.is_closed()).then(|| link.handle.clone())
}

/// True while the connection to `address` is up.
pub fn connected(address: &Address) -> bool {
    link(address).is_some()
}

/// Drop the connection to `address`, if there is one.
pub fn hang_up(address: &Address) {
    let old = {
        let mut slot = LINK.lock().unwrap();
        match slot.as_ref() {
            Some(link) if link.address == *address => slot.take(),
            _ => None,
        }
    };
    if let Some(link) = old {
        RUNTIME.block_on(async {
            let _ = link
                .handle
                .disconnect(Disconnect::ByApplication, "", "en")
                .await;
        });
    }
}

/// What the app asks of a channel.
enum Op {
    Data(Vec<u8>),
    Resize(u16, u16),
    Close,
}

/// Pass bytes between a channel and a pair of blocking ends until either
/// side closes.
async fn carry(mut channel: Channel<Msg>, mut ops: UnboundedReceiver<Op>, out: Sender<Vec<u8>>) {
    loop {
        tokio::select! {
            op = ops.recv() => match op {
                Some(Op::Data(bytes)) => {
                    if channel.data_bytes(bytes).await.is_err() {
                        break;
                    }
                }
                Some(Op::Resize(cols, rows)) => {
                    let _ = channel.window_change(cols.into(), rows.into(), 0, 0).await;
                }
                Some(Op::Close) | None => break,
            },
            message = channel.wait() => match message {
                Some(ChannelMsg::Data { data }) => {
                    if out.send(data.to_vec()).is_err() {
                        break;
                    }
                }
                Some(ChannelMsg::Close) | None => break,
                _ => {}
            },
        }
    }
    let _ = channel.close().await;
}

/// The reading end of a channel.
struct ChannelReader {
    chunks: Receiver<Vec<u8>>,
    chunk: Vec<u8>,
    at: usize,
}

impl Read for ChannelReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while self.at == self.chunk.len() {
            match self.chunks.recv() {
                Ok(chunk) => {
                    self.chunk = chunk;
                    self.at = 0;
                }
                // The channel closed.
                Err(_) => return Ok(0),
            }
        }
        let n = buf.len().min(self.chunk.len() - self.at);
        buf[..n].copy_from_slice(&self.chunk[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// The writing end of a channel.
struct ChannelWriter(UnboundedSender<Op>);

impl Write for ChannelWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .send(Op::Data(buf.to_vec()))
            .map_err(|_| std::io::ErrorKind::BrokenPipe)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

type Ends = (ChannelReader, UnboundedSender<Op>);

/// Start `line` on the other machine and return blocking ends for it. With
/// `size`, the command gets a terminal of that many columns and rows.
async fn open(handle: &Handle<Client>, line: &str, size: Option<(u16, u16)>) -> Result<Ends, String> {
    let channel = handle
        .channel_open_session()
        .await
        .map_err(|e| e.to_string())?;
    if let Some((cols, rows)) = size {
        channel
            .request_pty(false, "xterm-256color", cols.into(), rows.into(), 0, 0, &[])
            .await
            .map_err(|e| e.to_string())?;
    }
    channel.exec(true, line).await.map_err(|e| e.to_string())?;
    let (ops, ops_rx) = unbounded_channel();
    let (out, chunks) = mpsc::channel();
    tokio::spawn(carry(channel, ops_rx, out));
    let reader = ChannelReader {
        chunks,
        chunk: Vec::new(),
        at: 0,
    };
    Ok((reader, ops))
}

/// Log in to `address` and run `line` there in a terminal. Replaces any
/// earlier connection.
pub fn terminal(
    address: &Address,
    line: &str,
    cols: u16,
    rows: u16,
    login: &Login,
) -> Result<Terminal, Refusal> {
    if let Some(old) = LINK.lock().unwrap().take() {
        RUNTIME.block_on(async {
            let _ = old.handle.disconnect(Disconnect::ByApplication, "", "en").await;
        });
    }
    let (handle, by_password) = RUNTIME.block_on(connect(address, login))?;
    let handle = Arc::new(handle);
    let (reader, ops) = RUNTIME.block_on(open(&handle, line, Some((cols, rows))))?;
    *LINK.lock().unwrap() = Some(Link {
        address: address.clone(),
        handle: handle.clone(),
    });

    let resize = ops.clone();
    let end = ops.clone();
    Ok(Terminal {
        reader: Box::new(reader),
        writer: Box::new(ChannelWriter(ops)),
        resize: Box::new(move |cols, rows| {
            resize
                .send(Op::Resize(cols, rows))
                .map_err(|_| "the connection has ended".to_string())
        }),
        // Ending the terminal ends the connection, as with the system ssh.
        end: Box::new(move || {
            let _ = end.send(Op::Close);
            let handle = handle.clone();
            RUNTIME.spawn(async move {
                let _ = handle.disconnect(Disconnect::ByApplication, "", "en").await;
            });
        }),
        wait: Box::new(|| {}),
        pid: None,
        by_password,
    })
}

/// Run `line` on the other machine through the terminal's connection, with
/// its input and output as a pipe.
pub fn pipe(address: &Address, line: &str) -> Result<Pipe, String> {
    let handle = link(address).ok_or("not connected")?;
    let (reader, ops) = RUNTIME.block_on(open(&handle, line, None))?;
    let end = ops.clone();
    Ok(Pipe {
        reader: Box::new(reader),
        writer: Box::new(ChannelWriter(ops)),
        end: Box::new(move || {
            let _ = end.send(Op::Close);
        }),
    })
}

/// What a finished command left behind.
pub struct Output {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Run `line` to completion on the other machine through the terminal's
/// connection, with `input` on its stdin.
pub fn run(address: &Address, line: &str, input: &str) -> Result<Output, String> {
    let handle = link(address).ok_or("not connected")?;
    let work = async {
        let mut channel = handle
            .channel_open_session()
            .await
            .map_err(|e| e.to_string())?;
        channel.exec(true, line).await.map_err(|e| e.to_string())?;
        if !input.is_empty() {
            channel
                .data_bytes(input.as_bytes().to_vec())
                .await
                .map_err(|e| e.to_string())?;
        }
        channel.eof().await.map_err(|e| e.to_string())?;
        let (mut stdout, mut stderr, mut status) = (Vec::new(), Vec::new(), None);
        while let Some(message) = channel.wait().await {
            match message {
                ChannelMsg::Data { data } => stdout.extend_from_slice(&data),
                ChannelMsg::ExtendedData { data, ext: 1 } => stderr.extend_from_slice(&data),
                ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        Ok(Output {
            success: status == Some(0),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        })
    };
    RUNTIME.block_on(async {
        match tokio::time::timeout(Duration::from_secs(15), work).await {
            Ok(result) => result,
            Err(_) => Err("the command took too long".to_string()),
        }
    })
}

#[cfg(test)]
mod tests {
    use russh::server::{self, Auth, Server as _, VerifiedPublicKey};

    use super::*;

    /// A stand-in for the other machine: it takes the password "right", and
    /// a key once `accepts` holds its public half.
    #[derive(Clone, Default)]
    struct Host {
        accepts: Arc<Mutex<Option<String>>>,
    }

    impl server::Server for Host {
        type Handler = Self;

        fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Self {
            self.clone()
        }
    }

    impl server::Handler for Host {
        type Error = russh::Error;

        async fn auth_password(&mut self, _user: &str, password: &str) -> Result<Auth, Self::Error> {
            Ok(if password == "right" { Auth::Accept } else { Auth::reject() })
        }

        async fn auth_publickey(
            &mut self,
            _user: &str,
            key: VerifiedPublicKey<'_>,
        ) -> Result<Auth, Self::Error> {
            let offered = key.public_key.to_openssh().ok();
            let accepted = offered.is_some() && *self.accepts.lock().unwrap() == offered;
            Ok(if accepted { Auth::Accept } else { Auth::reject() })
        }
    }

    fn serve(host: Host) -> u16 {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let config = Arc::new(server::Config {
            auth_rejection_time: Duration::ZERO,
            keys: vec![key],
            ..Default::default()
        });
        let socket = RUNTIME
            .block_on(tokio::net::TcpListener::bind(("127.0.0.1", 0)))
            .unwrap();
        let port = socket.local_addr().unwrap().port();
        RUNTIME.spawn(async move {
            let mut host = host;
            let _ = host.run_on_socket(config, &socket).await;
        });
        port
    }

    /// The questions a login goes through: trust the host's key, then the
    /// app's key or a password; and a host whose key has changed.
    #[test]
    fn login_asks_before_trusting_and_falls_back_to_a_password() {
        let store = std::env::temp_dir().join(format!("ravelall-login-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&store);
        set_store(store.clone());

        let host = Host::default();
        let address = Address {
            user: "someone".into(),
            host: "127.0.0.1".into(),
            port: serve(host.clone()),
        };
        let try_login = |password: Option<&str>, trust: Option<&str>| {
            let login = Login {
                password: password.map(String::from),
                trust: trust.map(String::from),
            };
            RUNTIME
                .block_on(connect(&address, &login))
                .map(|(_, by_password)| by_password)
        };

        // A new host is not trusted unasked, nor on another key's fingerprint.
        let first = try_login(None, None);
        let Err(Refusal::HostKey { fingerprint, changed: false, .. }) = first else {
            panic!("a new host must be asked about, got {first:?}");
        };
        assert!(fingerprint.starts_with("SHA256:"));
        assert!(matches!(
            try_login(None, Some("SHA256:other")),
            Err(Refusal::HostKey { changed: false, .. })
        ));
        assert!(!store.join("known-hosts.json").exists());

        // Trusted: now the host refuses the app's key and offers a password.
        let Err(Refusal::Login { password: true, wrong: false, public_key, .. }) =
            try_login(None, Some(&fingerprint))
        else {
            panic!("the key must be refused first");
        };
        assert!(public_key.starts_with("ssh-ed25519 ") && public_key.ends_with(" ravelall"));
        assert_eq!(public_key, super::public_key().unwrap());

        // The trust was recorded; a wrong password is said to be wrong.
        assert!(matches!(
            try_login(Some("wrong"), None),
            Err(Refusal::Login { wrong: true, .. })
        ));
        assert_eq!(try_login(Some("right"), None).ok(), Some(true));

        // With the app's key on the host, no password is needed.
        // (The host compares the key itself, without the comment.)
        let bare = public_key.rsplit_once(' ').unwrap().0.to_string();
        *host.accepts.lock().unwrap() = Some(bare);
        assert_eq!(try_login(None, None).ok(), Some(false));

        // The key file is the user's alone.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(store.join("ssh-key")).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        // Another machine answering at the same address is not trusted
        // until the user says so.
        let other = Address {
            port: serve(Host::default()),
            ..address.clone()
        };
        let file = store.join("known-hosts.json");
        let recorded = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, recorded.replace(&address.name(), &other.name())).unwrap();
        let login = Login::default();
        assert!(matches!(
            RUNTIME.block_on(connect(&other, &login)).map(|_| ()),
            Err(Refusal::HostKey { changed: true, .. })
        ));

        let _ = std::fs::remove_dir_all(&store);
    }
}
