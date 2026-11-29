//! Background connection to the server.
//!
//! [`Connection::start`] spawns a thread running a small Tokio runtime. The UI
//! talks to it with [`Command`]s and receives [`ClientEvent`]s through a
//! standard channel, so both immediate-mode GUIs and terminal UIs can poll it
//! without being async themselves. File transfers (reading, writing, chunking)
//! are handled entirely here and reported as [`TransferEvent`]s.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use futures::{SinkExt, StreamExt};
use icq_protocol::{
    with_default_port, ClientCodec, ClientMsg, ServerMsg, Uin, UserSummary, FILE_CHUNK_SIZE,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::codec::{FramedRead, FramedWrite};

use crate::tls::{self, KnownServers, TlsInfo};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const PING_INTERVAL: Duration = Duration::from_secs(30);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);
/// File chunks queued ahead of the socket (keeps chat responsive).
const BULK_QUEUE: usize = 16;

#[derive(Clone, Debug)]
pub struct ConnectOptions {
    /// `host` or `host:port`.
    pub server: String,
    pub tls: bool,
    /// Accept (and pin) a certificate that differs from the pinned one.
    pub trust_new_certificate: bool,
    /// Where received files are saved.
    pub download_dir: PathBuf,
    /// File storing pinned certificate fingerprints (`None`: don't persist).
    pub known_servers: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub enum Command {
    Send(ClientMsg),
    SendFile { to: Uin, path: PathBuf },
    AcceptFile { transfer_id: u64 },
    RejectFile { transfer_id: u64 },
    CancelFile { transfer_id: u64 },
    Disconnect,
}

#[derive(Clone, Debug)]
pub enum TransferEvent {
    /// Someone offers us a file; answer with Accept/RejectFile.
    Incoming {
        transfer_id: u64,
        from: UserSummary,
        file_name: String,
        size: u64,
    },
    /// Our offer reached the server and waits for the peer's answer.
    Outgoing {
        transfer_id: u64,
        to: Uin,
        file_name: String,
        size: u64,
        path: PathBuf,
    },
    /// Data started flowing. For incoming files `path` is the destination.
    Started { transfer_id: u64, path: PathBuf },
    Progress { transfer_id: u64, bytes: u64 },
    Completed { transfer_id: u64, path: PathBuf },
    Failed { transfer_id: u64, reason: String },
    Rejected { transfer_id: u64 },
}

#[derive(Clone, Debug)]
pub enum ClientEvent {
    Connected { server: String, tls: Option<TlsInfo> },
    /// Any server message except file-transfer ones.
    Server(ServerMsg),
    Transfer(TransferEvent),
    /// Something failed locally (e.g. a file to send could not be read).
    LocalError(String),
    /// The connection ended (or never started). Always the last event.
    Disconnected { reason: String },
}

#[derive(Clone)]
struct EventSink {
    tx: std::sync::mpsc::Sender<ClientEvent>,
    notify: Arc<dyn Fn() + Send + Sync>,
}

impl EventSink {
    fn emit(&self, ev: ClientEvent) {
        let _ = self.tx.send(ev);
        (self.notify)();
    }

    fn transfer(&self, ev: TransferEvent) {
        self.emit(ClientEvent::Transfer(ev));
    }
}

/// Handle to a running connection. Dropping it disconnects.
pub struct Connection {
    tx: mpsc::UnboundedSender<Command>,
}

impl Connection {
    /// Starts connecting in the background. `notify` is called after every
    /// event is queued (use it to wake up the UI).
    pub fn start(
        opts: ConnectOptions,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> (Connection, std::sync::mpsc::Receiver<ClientEvent>) {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, ev_rx) = std::sync::mpsc::channel();
        let sink = EventSink {
            tx: ev_tx,
            notify: Arc::new(notify),
        };
        let spawn = std::thread::Builder::new()
            .name("icq-net".into())
            .spawn({
                let sink = sink.clone();
                move || {
                    let rt = match tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    {
                        Ok(rt) => rt,
                        Err(e) => {
                            sink.emit(ClientEvent::Disconnected {
                                reason: format!("cannot start runtime: {e}"),
                            });
                            return;
                        }
                    };
                    rt.block_on(async {
                        let reason = match session(opts, cmd_rx, sink.clone()).await {
                            Ok(reason) => reason,
                            Err(e) => format!("{e:#}"),
                        };
                        sink.emit(ClientEvent::Disconnected { reason });
                    });
                }
            });
        if let Err(e) = spawn {
            sink.emit(ClientEvent::Disconnected {
                reason: format!("cannot start network thread: {e}"),
            });
        }
        (Connection { tx: cmd_tx }, ev_rx)
    }

    pub fn send(&self, msg: ClientMsg) {
        let _ = self.tx.send(Command::Send(msg));
    }

    pub fn command(&self, cmd: Command) {
        let _ = self.tx.send(cmd);
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Disconnect);
    }
}

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

async fn session(
    opts: ConnectOptions,
    mut cmd_rx: mpsc::UnboundedReceiver<Command>,
    sink: EventSink,
) -> Result<String> {
    let addr = with_default_port(&opts.server);
    let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(&addr))
        .await
        .map_err(|_| anyhow!("Timed out connecting to {addr}"))?
        .with_context(|| format!("Cannot connect to {addr}"))?;
    let _ = tcp.set_nodelay(true);

    let (stream, tls_info): (Box<dyn Stream>, Option<TlsInfo>) = if opts.tls {
        let mut known = KnownServers::load(opts.known_servers.as_deref());
        let (s, info) = tokio::time::timeout(
            CONNECT_TIMEOUT,
            tls::connect(tcp, &addr, &mut known, opts.trust_new_certificate),
        )
        .await
        .map_err(|_| anyhow!("TLS handshake with {addr} timed out (is the server using TLS?)"))??;
        (Box::new(s), Some(info))
    } else {
        (Box::new(tcp), None)
    };
    sink.emit(ClientEvent::Connected {
        server: addr.clone(),
        tls: tls_info,
    });

    let (r, w) = tokio::io::split(stream);
    let mut reader = FramedRead::new(r, ClientCodec::default());
    let mut writer = FramedWrite::new(w, ClientCodec::default());
    // Two queues: control messages (unbounded, prioritised) and file chunks
    // (bounded, so readers of big files are throttled by the socket).
    let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<ClientMsg>();
    let (bulk_tx, mut bulk_rx) = mpsc::channel::<ClientMsg>(BULK_QUEUE);
    let writer_task = tokio::spawn(async move {
        let mut bulk_open = true;
        loop {
            let msg = tokio::select! {
                biased;
                m = ctrl_rx.recv() => match m {
                    Some(m) => m,
                    None => break,
                },
                m = bulk_rx.recv(), if bulk_open => match m {
                    Some(m) => m,
                    None => { bulk_open = false; continue; }
                },
            };
            let last = matches!(msg, ClientMsg::Logout);
            if writer.send(msg).await.is_err() || last {
                break;
            }
        }
        let _ = writer.close().await;
    });

    let mut files = Files {
        download_dir: opts.download_dir.clone(),
        sink: sink.clone(),
        ctrl: ctrl_tx.clone(),
        bulk: bulk_tx,
        next_token: 1,
        pending_offers: HashMap::new(),
        outgoing: HashMap::new(),
        offers: HashMap::new(),
        incoming: HashMap::new(),
    };

    let mut ping = tokio::time::interval(PING_INTERVAL);
    ping.tick().await;
    let reason = loop {
        tokio::select! {
            cmd = cmd_rx.recv() => match cmd {
                None | Some(Command::Disconnect) => {
                    let _ = ctrl_tx.send(ClientMsg::Logout);
                    break "Disconnected".to_string();
                }
                Some(Command::Send(m)) => {
                    let _ = ctrl_tx.send(m);
                }
                Some(cmd) => files.command(cmd).await,
            },
            frame = reader.next() => match frame {
                None => break "Connection closed by the server".to_string(),
                Some(Err(e)) => break format!("Connection error: {e}"),
                Some(Ok(ServerMsg::Kicked { reason })) => {
                    sink.emit(ClientEvent::Server(ServerMsg::Kicked { reason: reason.clone() }));
                    break reason;
                }
                Some(Ok(msg)) => {
                    if let Some(msg) = files.handle_server(msg).await {
                        sink.emit(ClientEvent::Server(msg));
                    }
                }
            },
            _ = ping.tick() => {
                let _ = ctrl_tx.send(ClientMsg::Ping);
            }
        }
    };

    files.abort_all().await;
    drop(files);
    drop(ctrl_tx);
    let _ = tokio::time::timeout(Duration::from_secs(3), writer_task).await;
    Ok(reason)
}

struct PendingOffer {
    to: Uin,
    path: PathBuf,
    file_name: String,
    size: u64,
}

struct Outgoing {
    path: PathBuf,
    size: u64,
    task: Option<JoinHandle<()>>,
}

struct Offer {
    file_name: String,
    size: u64,
}

struct Incoming {
    file: tokio::fs::File,
    path: PathBuf,
    size: u64,
    received: u64,
    last_report: Instant,
}

struct Files {
    download_dir: PathBuf,
    sink: EventSink,
    ctrl: mpsc::UnboundedSender<ClientMsg>,
    bulk: mpsc::Sender<ClientMsg>,
    next_token: u64,
    pending_offers: HashMap<u64, PendingOffer>,
    outgoing: HashMap<u64, Outgoing>,
    offers: HashMap<u64, Offer>,
    incoming: HashMap<u64, Incoming>,
}

/// Picks a path in `dir` for `name` that does not exist yet.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let name = Path::new(name)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty() && n != "." && n != "..")
        .unwrap_or_else(|| "file".to_string());
    let candidate = dir.join(&name);
    if !candidate.exists() {
        return candidate;
    }
    let p = Path::new(&name);
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = p
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    (1..)
        .map(|i| dir.join(format!("{stem} ({i}){ext}")))
        .find(|p| !p.exists())
        .expect("infinite iterator")
}

impl Files {
    fn send_ctrl(&self, msg: ClientMsg) {
        let _ = self.ctrl.send(msg);
    }

    async fn command(&mut self, cmd: Command) {
        match cmd {
            Command::SendFile { to, path } => {
                let meta = match tokio::fs::metadata(&path).await {
                    Ok(m) if m.is_file() => m,
                    Ok(_) => {
                        self.sink.emit(ClientEvent::LocalError(format!(
                            "{} is not a regular file",
                            path.display()
                        )));
                        return;
                    }
                    Err(e) => {
                        self.sink.emit(ClientEvent::LocalError(format!(
                            "Cannot read {}: {e}",
                            path.display()
                        )));
                        return;
                    }
                };
                let file_name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "file".into());
                let token = self.next_token;
                self.next_token += 1;
                self.send_ctrl(ClientMsg::FileOffer {
                    to,
                    file_name: file_name.clone(),
                    size: meta.len(),
                    token,
                });
                self.pending_offers.insert(
                    token,
                    PendingOffer {
                        to,
                        path,
                        file_name,
                        size: meta.len(),
                    },
                );
            }
            Command::AcceptFile { transfer_id } => {
                let Some(offer) = self.offers.remove(&transfer_id) else {
                    return;
                };
                match self.open_destination(&offer.file_name).await {
                    Ok((file, path)) => {
                        self.send_ctrl(ClientMsg::FileRespond {
                            transfer_id,
                            accept: true,
                        });
                        self.sink.transfer(TransferEvent::Started {
                            transfer_id,
                            path: path.clone(),
                        });
                        self.incoming.insert(
                            transfer_id,
                            Incoming {
                                file,
                                path,
                                size: offer.size,
                                received: 0,
                                last_report: Instant::now(),
                            },
                        );
                    }
                    Err(e) => {
                        self.send_ctrl(ClientMsg::FileRespond {
                            transfer_id,
                            accept: false,
                        });
                        self.sink.transfer(TransferEvent::Failed {
                            transfer_id,
                            reason: format!("Cannot save file: {e:#}"),
                        });
                    }
                }
            }
            Command::RejectFile { transfer_id } => {
                if self.offers.remove(&transfer_id).is_some() {
                    self.send_ctrl(ClientMsg::FileRespond {
                        transfer_id,
                        accept: false,
                    });
                    self.sink.transfer(TransferEvent::Rejected { transfer_id });
                }
            }
            Command::CancelFile { transfer_id } => {
                if self.offers.remove(&transfer_id).is_some() {
                    self.send_ctrl(ClientMsg::FileRespond {
                        transfer_id,
                        accept: false,
                    });
                    self.sink.transfer(TransferEvent::Rejected { transfer_id });
                    return;
                }
                let known = self.drop_transfer(transfer_id).await;
                if known {
                    self.send_ctrl(ClientMsg::FileCancel { transfer_id });
                    self.sink.transfer(TransferEvent::Failed {
                        transfer_id,
                        reason: "Cancelled".into(),
                    });
                }
            }
            Command::Send(_) | Command::Disconnect => unreachable!("handled by session"),
        }
    }

    async fn open_destination(&self, name: &str) -> Result<(tokio::fs::File, PathBuf)> {
        tokio::fs::create_dir_all(&self.download_dir)
            .await
            .with_context(|| format!("creating {}", self.download_dir.display()))?;
        let path = unique_path(&self.download_dir, name);
        let file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .await
            .with_context(|| format!("creating {}", path.display()))?;
        Ok((file, path))
    }

    /// Forgets a transfer, stopping its task and deleting partial downloads.
    async fn drop_transfer(&mut self, transfer_id: u64) -> bool {
        if let Some(out) = self.outgoing.remove(&transfer_id) {
            if let Some(task) = out.task {
                task.abort();
            }
            return true;
        }
        if let Some(inc) = self.incoming.remove(&transfer_id) {
            drop(inc.file);
            let _ = tokio::fs::remove_file(&inc.path).await;
            return true;
        }
        false
    }

    async fn abort_all(&mut self) {
        let ids: Vec<u64> = self
            .outgoing
            .keys()
            .chain(self.incoming.keys())
            .copied()
            .collect();
        for id in ids {
            let was_incoming = self.incoming.contains_key(&id);
            let finished = self
                .outgoing
                .get(&id)
                .and_then(|o| o.task.as_ref())
                .is_some_and(|t| t.is_finished());
            self.drop_transfer(id).await;
            if was_incoming || !finished {
                self.sink.transfer(TransferEvent::Failed {
                    transfer_id: id,
                    reason: "Disconnected".into(),
                });
            }
        }
    }

    /// Consumes file-transfer messages; returns everything else.
    async fn handle_server(&mut self, msg: ServerMsg) -> Option<ServerMsg> {
        match msg {
            ServerMsg::FileOfferSent { token, transfer_id } => {
                if let Some(p) = self.pending_offers.remove(&token) {
                    self.sink.transfer(TransferEvent::Outgoing {
                        transfer_id,
                        to: p.to,
                        file_name: p.file_name,
                        size: p.size,
                        path: p.path.clone(),
                    });
                    self.outgoing.insert(
                        transfer_id,
                        Outgoing {
                            path: p.path,
                            size: p.size,
                            task: None,
                        },
                    );
                }
                None
            }
            ServerMsg::FileOffer {
                transfer_id,
                from,
                file_name,
                size,
            } => {
                self.offers.insert(
                    transfer_id,
                    Offer {
                        file_name: file_name.clone(),
                        size,
                    },
                );
                self.sink.transfer(TransferEvent::Incoming {
                    transfer_id,
                    from,
                    file_name,
                    size,
                });
                None
            }
            ServerMsg::FileResponse {
                transfer_id,
                accepted,
            } => {
                if !accepted {
                    if self.outgoing.remove(&transfer_id).is_some() {
                        self.sink.transfer(TransferEvent::Rejected { transfer_id });
                    }
                    return None;
                }
                if let Some(out) = self.outgoing.get_mut(&transfer_id) {
                    self.sink.transfer(TransferEvent::Started {
                        transfer_id,
                        path: out.path.clone(),
                    });
                    out.task = Some(tokio::spawn(send_file(
                        transfer_id,
                        out.path.clone(),
                        out.size,
                        self.bulk.clone(),
                        self.ctrl.clone(),
                        self.sink.clone(),
                    )));
                }
                None
            }
            ServerMsg::FileChunk {
                transfer_id,
                offset,
                data,
            } => {
                let Some(inc) = self.incoming.get_mut(&transfer_id) else {
                    return None;
                };
                let result = if offset != inc.received {
                    Err(anyhow!("out-of-order data"))
                } else if inc.received + data.len() as u64 > inc.size {
                    Err(anyhow!("received more data than announced"))
                } else {
                    inc.file.write_all(&data).await.map_err(Into::into)
                };
                match result {
                    Ok(()) => {
                        inc.received += data.len() as u64;
                        if inc.last_report.elapsed() >= PROGRESS_INTERVAL {
                            inc.last_report = Instant::now();
                            self.sink.transfer(TransferEvent::Progress {
                                transfer_id,
                                bytes: inc.received,
                            });
                        }
                    }
                    Err(e) => {
                        self.drop_transfer(transfer_id).await;
                        self.send_ctrl(ClientMsg::FileCancel { transfer_id });
                        self.sink.transfer(TransferEvent::Failed {
                            transfer_id,
                            reason: format!("Write failed: {e:#}"),
                        });
                    }
                }
                None
            }
            ServerMsg::FileDone { transfer_id } => {
                if let Some(mut inc) = self.incoming.remove(&transfer_id) {
                    let size = inc.size;
                    let flushed = inc.file.flush().await.and(inc.file.sync_all().await);
                    drop(inc.file);
                    if let Err(e) = flushed {
                        let _ = tokio::fs::remove_file(&inc.path).await;
                        self.sink.transfer(TransferEvent::Failed {
                            transfer_id,
                            reason: format!("Write failed: {e}"),
                        });
                    } else if inc.received != size {
                        let _ = tokio::fs::remove_file(&inc.path).await;
                        self.sink.transfer(TransferEvent::Failed {
                            transfer_id,
                            reason: format!("Incomplete file ({} of {size} bytes)", inc.received),
                        });
                    } else {
                        self.sink.transfer(TransferEvent::Progress {
                            transfer_id,
                            bytes: inc.received,
                        });
                        self.sink.transfer(TransferEvent::Completed {
                            transfer_id,
                            path: inc.path,
                        });
                    }
                }
                None
            }
            ServerMsg::FileCancelled {
                transfer_id,
                reason,
            } => {
                let was_offer = self.offers.remove(&transfer_id).is_some();
                if self.drop_transfer(transfer_id).await || was_offer {
                    self.sink
                        .transfer(TransferEvent::Failed { transfer_id, reason });
                }
                None
            }
            other => Some(other),
        }
    }
}

async fn send_file(
    transfer_id: u64,
    path: PathBuf,
    size: u64,
    bulk: mpsc::Sender<ClientMsg>,
    ctrl: mpsc::UnboundedSender<ClientMsg>,
    sink: EventSink,
) {
    let result: Result<()> = async {
        let mut file = tokio::fs::File::open(&path)
            .await
            .with_context(|| format!("opening {}", path.display()))?;
        let mut buf = vec![0u8; FILE_CHUNK_SIZE];
        let mut offset = 0u64;
        let mut last_report = Instant::now();
        loop {
            let n = file.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            if offset + n as u64 > size {
                bail!("the file grew while being sent");
            }
            bulk.send(ClientMsg::FileChunk {
                transfer_id,
                offset,
                data: buf[..n].to_vec(),
            })
            .await
            .map_err(|_| anyhow!("connection closed"))?;
            offset += n as u64;
            if last_report.elapsed() >= PROGRESS_INTERVAL {
                last_report = Instant::now();
                sink.transfer(TransferEvent::Progress {
                    transfer_id,
                    bytes: offset,
                });
            }
        }
        if offset != size {
            bail!("the file shrank while being sent");
        }
        bulk.send(ClientMsg::FileDone { transfer_id })
            .await
            .map_err(|_| anyhow!("connection closed"))?;
        Ok(())
    }
    .await;
    match result {
        Ok(()) => {
            sink.transfer(TransferEvent::Progress {
                transfer_id,
                bytes: size,
            });
            sink.transfer(TransferEvent::Completed { transfer_id, path });
        }
        Err(e) => {
            let _ = ctrl.send(ClientMsg::FileCancel { transfer_id });
            sink.transfer(TransferEvent::Failed {
                transfer_id,
                reason: format!("{e:#}"),
            });
        }
    }
}
