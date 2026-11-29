//! Helpers shared by the end-to-end tests: devices on this machine, each with its own folder, a
//! network node, and the test platform standing in for a screen.
#![allow(dead_code)]

use anyhow::Result;
use rd_core::roster::Roles;
use rd_core::store::{DeviceInfo, Home};
use rd_core::Perms;
use rd_net::ctrl::{self, ConnectOptions, Session};
use rd_net::host::{self, HostOptions, Running};
use rd_net::join::{self, JoinCode};
use rd_net::NetOptions;
use rd_platform::test_backend::{self, TestHandle};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::Duration;

pub fn home(dir: &std::path::Path, name: &str) -> Home {
    Home { dir: dir.join(name) }
}

pub fn info(name: &str, host: bool, controller: bool) -> DeviceInfo {
    DeviceInfo { name: name.into(), roles: Roles { host, controller } }
}

/// Tests share the machine: let every host pick a free port.
pub fn random_port(h: &Home) {
    let mut p = h.policy().unwrap();
    p.port = 0;
    h.save_policy(&p).unwrap();
}

/// Same machine: say 127.0.0.1 in the address records.
pub fn local_net() -> NetOptions {
    NetOptions { advertise_loopback: true, ..NetOptions::default() }
}

/// Start a member's node. `can_be_controlled` gives it the test screen.
pub async fn start_node(h: &Home, handle: Option<TestHandle>, net: NetOptions) -> Running {
    let platform: Option<host::PlatformFactory> = handle.map(|handle| {
        let f: host::PlatformFactory = Arc::new(move || Ok(test_backend::platform(handle.clone())));
        f
    });
    host::start(Home { dir: h.dir.clone() }, HostOptions { net, platform, approver: None, mesh: rd_net::mesh::Mesh::new() })
        .await
        .unwrap()
}

pub fn loopback(addrs: &[String]) -> Vec<String> {
    let mut v: Vec<String> = addrs.to_vec();
    if let Some(port) = addrs.iter().filter_map(|a| a.parse::<std::net::SocketAddr>().ok()).map(|a| a.port()).next() {
        v.insert(0, format!("127.0.0.1:{port}"));
    }
    v
}

/// What each side of a join was shown and answered.
#[derive(Default)]
pub struct Seen {
    pub first_words: std::sync::Mutex<Option<String>>,
    pub new_words: std::sync::Mutex<Option<String>>,
    pub first_name: std::sync::Mutex<Option<String>>,
    /// Each side noted, before answering, that the other side's prompt was already on screen too.
    pub first_saw_other: AtomicBool,
    pub new_saw_other: AtomicBool,
}

fn wait_for(flag: &std::sync::Mutex<Option<String>>) -> bool {
    for _ in 0..200 {
        if flag.lock().unwrap().is_some() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// Open an invitation on a running first device and return its code.
pub fn invite(first: &Home, running: &Running) -> JoinCode {
    let id = first.device_key().unwrap().public();
    running.mesh.open_invite(first, id, &loopback(&running.addrs), None).unwrap()
}

/// A new device joins with `code`. The first device must have a running node. Both people say
/// `first_says` / `new_says` to the check words.
pub async fn join_with(
    running: &Running,
    new: &Home,
    code: &JoinCode,
    first_says: bool,
    new_says: bool,
) -> (Result<join::Joined>, Arc<Seen>) {
    let seen = Arc::new(Seen::default());
    let s_first = seen.clone();
    running.mesh.set_join_confirm(Arc::new(move |check, name, _roles| {
        *s_first.first_words.lock().unwrap() = Some(check.to_string());
        *s_first.first_name.lock().unwrap() = Some(name.to_string());
        let other = wait_for(&s_first.new_words);
        s_first.first_saw_other.store(other, SeqCst);
        first_says
    }));
    let s_new = seen.clone();
    let r = join::join(new, &local_net(), code, move |check| {
        *s_new.new_words.lock().unwrap() = Some(check.to_string());
        let other = wait_for(&s_new.first_words);
        s_new.new_saw_other.store(other, SeqCst);
        new_says
    })
    .await;
    (r, seen)
}

pub async fn join_ok(first: &Home, running: &Running, new: &Home) -> join::Joined {
    let code = invite(first, running);
    let (r, _) = join_with(running, new, &code, true, true).await;
    r.unwrap()
}

pub async fn connect(h: &Home, target: &str, addrs: &[String], request: Perms) -> Result<Session> {
    ctrl::connect(h, target, ConnectOptions::new(NetOptions::default(), addrs.to_vec(), request)).await
}

/// Wait (bounded) until `f` is true, poking `nodes` so the sync loops run now.
pub async fn until(nodes: &[&Running], what: &str, f: impl Fn() -> bool) {
    for _ in 0..150 {
        if f() {
            return;
        }
        for n in nodes {
            n.mesh.poke();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out waiting for: {what}");
}
