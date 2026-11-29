//! The network's own relay. It forwards encrypted packets between members that cannot reach each
//! other directly, and it is the meeting point that lets two members behind home routers punch a hole
//! to each other. It runs on a computer with a public address that you control.
//!
//! What it can see: which device keys connect to it, from which IP addresses, when, and how many bytes
//! pass. What it cannot see: anything inside a session (screens, keys, clipboard, files), because
//! those are encrypted end to end between the two devices. It cannot add a member (that needs the
//! network key) and it serves only devices in the roster it holds, so a stranger who finds its
//! address cannot use it. The relay is itself a member of the network (without being controllable), which is how
//! it gets the roster and its updates; that means it also holds the member list (device names and
//! keys) and the members' address records.

use anyhow::{Context, Result};
use iroh_relay::server::{AcmeConfig, Access, AccessControl, CertConfig, ClientRequest, QuicConfig, RelayConfig, Server, ServerConfig, TlsConfig};
use rd_core::store::Home;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug)]
struct RosterOnly {
    home_dir: PathBuf,
}

impl AccessControl for RosterOnly {
    async fn on_connect(&self, req: &ClientRequest) -> Access {
        let home = Home { dir: self.home_dir.clone() };
        // Read the roster on every connect, so a removed device is refused at once.
        match home.roster() {
            Ok(Some(r)) if r.device(&req.endpoint_id()).is_some() => Access::Allow,
            _ => {
                tracing::info!("relay refused {}", req.endpoint_id().fmt_short());
                Access::Deny { reason: Some("not in the network".into()) }
            }
        }
    }
}

/// How the relay is reached from outside.
pub enum Tls {
    /// No TLS: plain HTTP. For a LAN, a tailnet, or tests; never across the open internet.
    None,
    /// Your own certificate and key (PEM files).
    Files { cert: PathBuf, key: PathBuf, https_bind: SocketAddr },
    /// A certificate from Let's Encrypt for this domain, kept in `cache`. Needs the domain to point
    /// at this server and port 443 reachable from the internet.
    LetsEncrypt { domain: String, contact: Option<String>, production: bool, cache: PathBuf, https_bind: SocketAddr },
}

pub struct RelayOptions {
    /// The plain HTTP address (with `Tls::None`, the only one).
    pub http_bind: SocketAddr,
    pub tls: Tls,
    /// UDP address for QUIC address discovery (how members learn their public address to punch
    /// holes). Needs TLS. Normally port 7842.
    pub quic_bind: Option<SocketAddr>,
}

pub struct RunningRelay {
    pub server: Server,
    pub url: String,
}

fn rustls_builder() -> Result<rustls::ConfigBuilder<rustls::ServerConfig, rustls::WantsVerifier>> {
    Ok(rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .context("TLS versions")?)
}

pub async fn start_with(home: &Home, opts: RelayOptions) -> Result<RunningRelay> {
    home.roster()?.context("the relay needs a roster to know who may use it: join the network first")?;
    let mut rc = RelayConfig::new(opts.http_bind);
    rc.access = Arc::new(RosterOnly { home_dir: home.dir.clone() });
    let mut quic = opts.quic_bind.map(QuicConfig::new);
    let mut url_host: Option<String> = None;
    match opts.tls {
        Tls::None => {
            anyhow::ensure!(quic.is_none(), "QUIC address discovery needs TLS");
        }
        Tls::Files { cert, key, https_bind } => {
            use rustls_pki_types::pem::PemObject;
            use rustls_pki_types::{CertificateDer, PrivateKeyDer};
            let certs = CertificateDer::pem_file_iter(&cert)
                .with_context(|| format!("cannot read {}", cert.display()))?
                .collect::<Result<Vec<_>, _>>()
                .with_context(|| format!("{} is not a PEM certificate", cert.display()))?;
            let key = PrivateKeyDer::from_pem_file(&key).with_context(|| format!("cannot read the key {}", key.display()))?;
            let cfg = rustls_builder()?.with_no_client_auth().with_single_cert(certs, key).context("the certificate and key do not fit")?;
            rc.tls = Some(TlsConfig::new(https_bind, CertConfig::Manual { server_config: cfg }));
        }
        Tls::LetsEncrypt { domain, contact, production, cache, https_bind } => {
            std::fs::create_dir_all(&cache).ok();
            let mut acme = AcmeConfig::letsencrypt(production).domains(vec![domain.clone()]).cache_path(cache);
            if let Some(c) = contact {
                acme = acme.contact(vec![format!("mailto:{c}")]);
            }
            let builder = rustls_builder()?.with_no_client_auth();
            rc.tls = Some(TlsConfig::new(https_bind, CertConfig::LetsEncrypt { acme_config: acme, server_config_builder: builder }));
            url_host = Some(domain);
        }
    }
    let tls_on = rc.tls.is_some();
    let mut cfg = ServerConfig::default();
    cfg.relay = Some(rc);
    if let Some(q) = quic.take() {
        cfg.quic = Some(q);
    }
    let server = Server::spawn(cfg).await.context("relay did not start")?;
    let url = if tls_on {
        let host = url_host.unwrap_or_else(|| "<this server's domain>".into());
        let port = server.https_addr().map(|a| a.port()).unwrap_or(443);
        if port == 443 { format!("https://{host}") } else { format!("https://{host}:{port}") }
    } else {
        format!("http://{}", server.http_addr().context("relay has no address")?)
    };
    Ok(RunningRelay { server, url })
}

/// Start a plain-HTTP relay (for a LAN, a tailnet, or tests).
pub async fn start(home: &Home, bind: SocketAddr) -> Result<RunningRelay> {
    start_with(home, RelayOptions { http_bind: bind, tls: Tls::None, quic_bind: None }).await
}
