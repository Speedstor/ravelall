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
use russh::keys::{load_secret_key, HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{Channel, ChannelMsg, Disconnect};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use crate::target::{Pipe, Terminal};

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
    fn name(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

struct Link {
    address: Address,
    handle: Arc<Handle<Client>>,
}

/// The connection in use. There is at most one: the app shows one tmux.
static LINK: Mutex<Option<Link>> = Mutex::new(None);

struct Client {
    name: String,
    /// Why the host's key was refused, for the error shown to the user.
    refused: Arc<Mutex<Option<String>>>,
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
                ),
                Err(e) => Err(format!("could not read the host's key: {e}")),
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

/// A host seen for the first time is recorded and accepted. A host whose key
/// differs from the recorded one is refused.
fn check_host_key(name: &str, key: &str, fingerprint: &str) -> Result<(), String> {
    let file = known_hosts_file()?;
    let mut known: BTreeMap<String, String> = std::fs::read_to_string(&file)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    match known.get(name) {
        Some(recorded) if recorded == key => Ok(()),
        Some(_) => Err(format!(
            "the key of {name} has changed (now {fingerprint}). \
             If that is expected, remove its entry from {}",
            file.display()
        )),
        None => {
            known.insert(name.to_string(), key.to_string());
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            }
            let text = serde_json::to_string_pretty(&known).map_err(|e| e.to_string())?;
            std::fs::write(&file, text + "\n").map_err(|e| format!("{}: {e}", file.display()))
        }
    }
}

/// Log in. For now with the private key file named by RAVELALL_SSH_KEY;
/// keys kept by the app and passwords come with the login screen.
async fn connect(address: &Address) -> Result<Handle<Client>, String> {
    let key_path = crate::target::setting("RAVELALL_SSH_KEY")
        .ok_or("no key to log in with (RAVELALL_SSH_KEY names a private key file)")?;
    let key = load_secret_key(&key_path, None).map_err(|e| format!("{key_path}: {e}"))?;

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
        refused: refused.clone(),
    };
    let connecting = client::connect(config, (address.host.as_str(), address.port), handler);
    let mut handle = match tokio::time::timeout(Duration::from_secs(10), connecting).await {
        Err(_) => return Err(format!("{} did not answer", address.name())),
        Ok(Err(e)) => {
            let why = refused.lock().unwrap().take();
            return Err(why.unwrap_or_else(|| format!("{}: {e}", address.name())));
        }
        Ok(Ok(handle)) => handle,
    };
    let hash = handle
        .best_supported_rsa_hash()
        .await
        .map_err(|e| e.to_string())?
        .flatten();
    let result = handle
        .authenticate_publickey(&address.user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
        .await
        .map_err(|e| e.to_string())?;
    if !result.success() {
        return Err(format!(
            "{} did not accept the key for {}",
            address.name(),
            address.user
        ));
    }
    Ok(handle)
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
pub fn terminal(address: &Address, line: &str, cols: u16, rows: u16) -> Result<Terminal, String> {
    if let Some(old) = LINK.lock().unwrap().take() {
        RUNTIME.block_on(async {
            let _ = old.handle.disconnect(Disconnect::ByApplication, "", "en").await;
        });
    }
    let handle = Arc::new(RUNTIME.block_on(connect(address))?);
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
