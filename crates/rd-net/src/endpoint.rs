use anyhow::{Context, Result};
use iroh::endpoint::{PortmapperConfig, presets};
use rd_core::mesh::{Via, is_tailscale};
use iroh::{Endpoint, EndpointAddr, RelayMap, RelayMode, RelayUrl, SecretKey, TransportAddr};
use std::net::SocketAddr;
use std::time::Duration;

/// How an endpoint binds and which relay it may use.
#[derive(Clone, Debug, Default)]
pub struct NetOptions {
    /// The owner's relay, for when no direct path works.
    pub relay: Option<String>,
    /// Listen only on these addresses (for example the Tailscale address).
    pub bind: Vec<SocketAddr>,
    /// Do not use direct IP paths at all (tests the relay path).
    pub relay_only: bool,
    /// Let the router open a port for us (UPnP, NAT-PMP). Off unless someone turns it on: the
    /// router's settings are the owner's to change.
    pub port_mapping: bool,
    /// Also tell the other members about 127.0.0.1 (tests on one machine only).
    pub advertise_loopback: bool,
}

pub fn parse_relay(url: &str) -> Result<RelayUrl> {
    url.parse::<RelayUrl>().with_context(|| format!("bad relay address {url:?}"))
}

pub async fn bind(key: SecretKey, alpns: Vec<Vec<u8>>, opts: &NetOptions) -> Result<Endpoint> {
    let mut b = Endpoint::builder(presets::Minimal).secret_key(key).alpns(alpns);
    if !opts.port_mapping {
        b = b.portmapper_config(PortmapperConfig::Disabled);
    }
    b = match &opts.relay {
        Some(url) => b.relay_mode(RelayMode::Custom(RelayMap::from(parse_relay(url)?))),
        None => b.relay_mode(RelayMode::Disabled),
    };
    if opts.relay_only {
        b = b.clear_ip_transports();
    } else if !opts.bind.is_empty() {
        b = b.clear_ip_transports();
        for a in &opts.bind {
            b = b.bind_addr(*a).map_err(|e| anyhow::anyhow!("bind {a}: {e:?}"))?;
        }
    }
    let ep = b.bind().await.context("could not open the network endpoint")?;
    Ok(ep)
}

/// The endpoint's direct addresses, waiting briefly for them to be known.
pub async fn direct_addrs(ep: &Endpoint) -> Vec<String> {
    for _ in 0..40 {
        let a: Vec<String> = ep.addr().ip_addrs().map(|s| s.to_string()).collect();
        if !a.is_empty() {
            return a;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    ep.bound_sockets()
        .into_iter()
        .filter(|s| !s.ip().is_unspecified())
        .map(|s| s.to_string())
        .collect()
}

/// The addresses other members can try for this endpoint: what it listens on, plus the Tailscale
/// address when Tailscale is on (it is one more way in, never a way to be trusted).
pub async fn local_addrs(ep: &Endpoint, opts: &NetOptions) -> Vec<String> {
    let mut out: Vec<String> = direct_addrs(ep)
        .await
        .into_iter()
        .filter(|a| match a.parse::<SocketAddr>() {
            Ok(sa) => !sa.ip().is_unspecified() && !sa.ip().is_loopback() && !is_link_local(&sa.ip()),
            Err(_) => false,
        })
        .collect();
    let port = ep.bound_sockets().iter().find(|s| s.is_ipv4()).map(|s| s.port());
    if let Some(port) = port {
        if opts.advertise_loopback {
            out.push(format!("127.0.0.1:{port}"));
        }
        if let Some(ts) = tailscale_ipv4() {
            let a = format!("{ts}:{port}");
            if !out.contains(&a) {
                out.push(a);
            }
        }
    }
    out.truncate(rd_core::mesh::MAX_ADDRS);
    out
}

fn is_link_local(ip: &std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => v4.is_link_local(),
        std::net::IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) == 0xfe80,
    }
}

/// How a live connection reaches the other device right now.
pub fn via_of(conn: &iroh::endpoint::Connection) -> Via {
    for p in conn.paths().iter() {
        if p.is_selected() {
            return match p.remote_addr() {
                TransportAddr::Ip(sa) if is_tailscale(&sa.ip()) => Via::Tailscale,
                TransportAddr::Ip(_) => Via::Direct,
                TransportAddr::Relay(_) => Via::Relay,
                _ => Via::Unknown,
            };
        }
    }
    Via::Unknown
}

/// Every address worth trying for a member: its signed record first, then what was saved by hand
/// or by an older version.
pub fn member_addrs(home: &rd_core::store::Home, id: &iroh::PublicKey) -> Vec<String> {
    let mut out = home.record_addrs(id);
    if let Ok(p) = home.peers()
        && let Some(saved) = p.addrs.get(&id.to_string())
    {
        for a in saved {
            if !out.contains(a) {
                out.push(a.clone());
            }
        }
    }
    out
}

/// Build the address to dial: saved IP addresses plus the relay, if any.
pub fn dial_addr(id: iroh::PublicKey, addrs: &[String], relay: Option<&str>) -> Result<EndpointAddr> {
    let mut parts = Vec::new();
    for a in addrs {
        if let Ok(s) = a.parse::<SocketAddr>() {
            parts.push(TransportAddr::Ip(s));
        }
    }
    if let Some(r) = relay {
        parts.push(TransportAddr::Relay(parse_relay(r)?));
    }
    anyhow::ensure!(!parts.is_empty(), "no address known for this device; pass --addr or set a relay");
    Ok(EndpointAddr::from_parts(id, parts))
}

/// The Tailscale IPv4 address of this machine, if Tailscale is running.
pub fn tailscale_ipv4() -> Option<std::net::Ipv4Addr> {
    // Test aid: pretend Tailscale is not there, to check that a LAN or direct path works on its own.
    if std::env::var_os("OTHERHAND_NO_TAILSCALE").is_some() {
        return None;
    }
    let candidates = [
        "tailscale",
        "/usr/bin/tailscale",
        "/usr/local/bin/tailscale",
        r"C:\Program Files\Tailscale\tailscale.exe",
    ];
    let home_bin = std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/bin/tailscale"));
    let mut tried: Vec<std::path::PathBuf> = candidates.iter().map(std::path::PathBuf::from).collect();
    if let Some(h) = home_bin {
        tried.push(h);
    }
    for bin in tried {
        let mut cmd = std::process::Command::new(&bin);
        cmd.args(["ip", "-4"]);
        #[cfg(windows)]
        {
            // The service's helper has no console; without this a console
            // window would flash up on the user's screen.
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        if let Ok(out) = cmd.output()
            && out.status.success()
            && let Some(line) = String::from_utf8_lossy(&out.stdout).lines().next()
            && let Ok(ip) = line.trim().parse::<std::net::Ipv4Addr>()
        {
            return Some(ip);
        }
    }
    None
}
