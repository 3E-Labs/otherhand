//! Controller side: open a session to a host in the roster.

use crate::endpoint::{self, NetOptions};
use anyhow::{Context, Result, bail, ensure};
use iroh::endpoint::{Connection, SendStream};
use rd_core::files::{self, Incoming};
use rd_core::frame::{Canvas, Frame};
use rd_core::names::ALPN_SESSION;
use rd_core::proto::{C2H, H2C, Monitor};
use rd_core::roster::{self, Update};
use rd_core::store::Home;
use rd_core::wire::{MAX_CONTROL, MAX_FRAME, read_msg, write_msg};
use rd_core::{Perms, PublicKey};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, watch};

pub struct ConnectOptions {
    pub net: NetOptions,
    /// Addresses to try instead of the ones the members have told us.
    pub addrs: Vec<String>,
    pub request: Perms,
    /// Dial from this endpoint (the running node's) instead of opening a new one.
    pub endpoint: Option<iroh::Endpoint>,
}

impl ConnectOptions {
    pub fn new(net: NetOptions, addrs: Vec<String>, request: Perms) -> ConnectOptions {
        ConnectOptions { net, addrs, request, endpoint: None }
    }
}

pub struct Session {
    pub endpoint: iroh::Endpoint,
    owns_endpoint: bool,
    pub conn: Connection,
    pub host_id: PublicKey,
    pub host_name: String,
    pub session_id: u64,
    pub granted: Perms,
    pub monitors: Vec<Monitor>,
    /// How the connection reached the other device when it opened.
    pub via: rd_core::mesh::Via,
    send: tokio::sync::Mutex<SendStream>,
    events: tokio::sync::Mutex<mpsc::Receiver<H2C>>,
    pub canvas: Arc<Mutex<Canvas>>,
    pub frames: watch::Receiver<u64>,
}

pub async fn connect(home: &Home, target: &str, mut opts: ConnectOptions) -> Result<Session> {
    let key = home.device_key()?;
    let info = home.info()?;
    ensure!(info.roles.controller, "this device is not set up as a controller");
    let roster = home.roster()?.context("this device has no roster yet; pair it first")?;
    let dev = roster.find(target).with_context(|| format!("no device called {target:?} in the roster"))?.clone();
    ensure!(dev.roles.host, "{} is not a host", dev.name);
    if opts.net.relay.is_none() {
        opts.net.relay = roster.relay.clone();
    }
    let addrs = if opts.addrs.is_empty() { endpoint::member_addrs(home, &dev.id) } else { opts.addrs.clone() };
    let (ep, owns_endpoint) = match opts.endpoint.clone() {
        Some(ep) => (ep, false),
        None => (endpoint::bind(key, vec![], &NetOptions { bind: vec![], ..opts.net.clone() }).await?, true),
    };
    let dial = endpoint::dial_addr(dev.id, &addrs, opts.net.relay.as_deref())?;
    let conn = tokio::time::timeout(Duration::from_secs(15), ep.connect(dial, ALPN_SESSION))
        .await
        .with_context(|| format!("timed out reaching {}", dev.name))?
        .with_context(|| format!("could not reach {}", dev.name))?;
    ensure!(conn.remote_id() == dev.id, "connected to the wrong device");
    let via = endpoint::via_of(&conn);

    let (mut send, mut recv) = conn.open_bi().await?;
    write_msg(
        &mut send,
        &C2H::Hello { client_name: info.name.clone(), request: opts.request, roster: home.signed_roster()? },
    )
    .await?;
    let welcome = match read_msg::<_, H2C>(&mut recv, MAX_CONTROL).await {
        Ok(Some(w)) => w,
        Ok(None) => bail!("{} closed the connection without saying why", dev.name),
        Err(e) => bail!("{} closed the connection without saying why ({e:#})", dev.name),
    };
    let (session_id, host_name, granted, monitors) = match welcome {
        H2C::Welcome { session_id, host_name, granted, monitors, roster: newer } => {
            if let Some(s) = newer
                && let Ok(Update::Newer(_)) = roster::consider(&roster, &s)
            {
                home.save_roster(&s)?;
            }
            (session_id, host_name, granted, monitors)
        }
        H2C::Denied { reason } => bail!("{} refused the session: {reason}", dev.name),
        other => bail!("unexpected first reply: {other:?}"),
    };
    if !opts.addrs.is_empty() {
        home.remember_addrs(&dev.id, &addrs)?;
    }

    let (ev_tx, ev_rx) = mpsc::channel(64);
    tokio::spawn(async move {
        while let Ok(Some(m)) = read_msg::<_, H2C>(&mut recv, MAX_CONTROL).await {
            if ev_tx.send(m).await.is_err() {
                break;
            }
        }
    });

    let canvas = Arc::new(Mutex::new(Canvas::default()));
    let (fr_tx, fr_rx) = watch::channel(0u64);
    if granted.contains(Perms::VIEW) {
        let conn2 = conn.clone();
        let canvas2 = canvas.clone();
        tokio::spawn(async move {
            let Ok(mut uni) = conn2.accept_uni().await else { return };
            while let Ok(Some(f)) = read_msg::<_, Frame>(&mut uni, MAX_FRAME).await {
                let ok = canvas2.lock().unwrap().apply(&f);
                if let Err(e) = ok {
                    tracing::warn!("bad frame from host: {e}");
                    break;
                }
                let _ = fr_tx.send(f.seq);
            }
        });
    }

    Ok(Session {
        endpoint: ep,
        owns_endpoint,
        via,
        conn,
        host_id: dev.id,
        host_name,
        session_id,
        granted,
        monitors,
        send: tokio::sync::Mutex::new(send),
        events: tokio::sync::Mutex::new(ev_rx),
        canvas,
        frames: fr_rx,
    })
}

impl Session {
    pub async fn send(&self, msg: &C2H) -> Result<()> {
        write_msg(&mut *self.send.lock().await, msg).await
    }

    /// Next message from the host, with a timeout.
    pub async fn next_event(&self, wait: Duration) -> Result<H2C> {
        let mut rx = self.events.lock().await;
        match tokio::time::timeout(wait, rx.recv()).await {
            Ok(Some(m)) => Ok(m),
            Ok(None) => bail!("the host closed the session"),
            Err(_) => bail!("no reply from the host in {wait:?}"),
        }
    }

    /// Wait for a reply, failing on `Failed` or `Closing`.
    async fn expect(&self, wait: Duration) -> Result<H2C> {
        match self.next_event(wait).await? {
            H2C::Failed { what, reason } => bail!("{what}: {reason}"),
            H2C::Closing { reason } => bail!("host ended the session: {reason}"),
            m => Ok(m),
        }
    }

    /// Wait until a full picture of the screen has arrived.
    pub async fn wait_for_picture(&mut self, wait: Duration) -> Result<Canvas> {
        ensure!(self.granted.contains(Perms::VIEW), "this session may not view the screen");
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            if self.canvas.lock().unwrap().ready {
                return Ok(self.canvas.lock().unwrap().clone());
            }
            tokio::time::timeout_at(deadline, self.frames.changed())
                .await
                .context("no picture arrived in time")??;
        }
    }

    pub async fn clipboard_get(&self) -> Result<String> {
        self.send(&C2H::ClipboardGet).await?;
        match self.expect(Duration::from_secs(10)).await? {
            H2C::ClipboardText { text } => Ok(text),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    pub async fn send_file(&self, path: &Path) -> Result<(String, u64)> {
        let name = path.file_name().and_then(|n| n.to_str()).context("file has no usable name")?;
        files::safe_name(name)?;
        let mut f = std::fs::File::open(path)?;
        let size = f.metadata()?.len();
        self.send(&C2H::FileOffer { name: name.into(), size }).await?;
        let mut h = Sha256::new();
        let mut buf = vec![0u8; files::CHUNK];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
            self.send(&C2H::FileChunk { data: buf[..n].to_vec() }).await?;
        }
        self.send(&C2H::FileEnd { sha256: h.finalize().into() }).await?;
        match self.expect(Duration::from_secs(60)).await? {
            H2C::FileStored { name, size } => Ok((name, size)),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    pub async fn list_files(&self) -> Result<Vec<(String, u64)>> {
        self.send(&C2H::FileList).await?;
        match self.expect(Duration::from_secs(10)).await? {
            H2C::FileListing { files } => Ok(files),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// Fetch a file from the host's outbox into `dir`, with the same name rules
    /// as the host uses (a host is not trusted with our paths either).
    pub async fn get_file(&self, name: &str, dir: &Path) -> Result<PathBuf> {
        self.send(&C2H::FileGet { name: name.into() }).await?;
        let mut inc = match self.expect(Duration::from_secs(10)).await? {
            H2C::FileStart { name, size } => Incoming::start(dir, &name, size)?,
            other => bail!("unexpected reply {other:?}"),
        };
        loop {
            match self.expect(Duration::from_secs(60)).await? {
                H2C::FileChunk { data } => inc.write(&data)?,
                H2C::FileEnd { sha256 } => return Ok(inc.finish(sha256)?.0),
                other => {
                    inc.abort();
                    bail!("unexpected reply {other:?}")
                }
            }
        }
    }

    pub async fn close(self) {
        let _ = self.send(&C2H::Bye).await;
        let _ = self.send.lock().await.finish();
        let _ = tokio::time::timeout(Duration::from_secs(2), self.conn.closed()).await;
        if self.owns_endpoint {
            self.endpoint.close().await;
        }
    }
}
