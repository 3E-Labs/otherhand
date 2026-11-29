//! End-to-end tests over real QUIC connections on this machine, with the test
//! platform standing in for a screen. They cover the permission gate, roster spread, file
//! transfer, clipboard, input, the audit log and the relay. Joining and the network itself
//! are in `mesh.rs`.

mod common;

use anyhow::Result;
use common::*;
use rd_core::audit::{self, Event};
use rd_core::proto::{Button, C2H, H2C};
use rd_core::wire::{MAX_CONTROL, read_msg, write_msg};
use rd_core::{Perms, names};
use rd_net::ctrl::{self, ConnectOptions};
use rd_net::{NetOptions, endpoint};
use rd_platform::test_backend::{self, Recorded, TestHandle};
use std::time::Duration;

async fn wait_input(handle: &TestHandle, want: usize) -> Vec<Recorded> {
    for _ in 0..100 {
        let v = handle.input.lock().unwrap().clone();
        if v.len() >= want {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    handle.input.lock().unwrap().clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn full_flow() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let laptop = home(tmp.path(), "laptop");
    let desk = home(tmp.path(), "desk");
    let tablet = home(tmp.path(), "tablet");
    laptop.init_owner(&info("laptop", false, true))?;
    desk.init(&info("desk", true, true))?;
    tablet.init(&info("tablet", false, true))?;
    random_port(&desk);
    random_port(&laptop);

    // The network starts on the laptop; the desk and the tablet join with a code each.
    let first = start_node(&laptop, None, local_net()).await;
    join_ok(&laptop, &first, &desk).await;
    join_ok(&laptop, &first, &tablet).await;
    assert_eq!(laptop.roster()?.unwrap().version, 3);
    // The tablet may only look.
    let tablet_id = tablet.device_key()?.public();
    rd_net::mesh::set_member_perms(&laptop, &tablet_id, Perms::VIEW)?;
    assert_eq!(laptop.roster()?.unwrap().version, 4);

    let handle = TestHandle::default();
    let running = start_node(&desk, Some(handle.clone()), local_net()).await;
    let addrs = loopback(&running.addrs);

    // --- Full session from the laptop.
    let mut s = connect(&laptop, "desk", &addrs, Perms::all()).await?;
    assert_eq!(s.granted, Perms::all());
    assert_eq!(s.host_name, "desk");
    assert_eq!(desk.roster()?.unwrap().version, 4, "the laptop's newer roster spread to the desk");
    assert_eq!(s.monitors.len(), 2);

    let pic = s.wait_for_picture(Duration::from_secs(10)).await?;
    assert_eq!((pic.width, pic.height), (test_backend::WIDTH, test_backend::HEIGHT));

    s.send(&C2H::PointerMove { x: 10, y: 20 }).await?;
    s.send(&C2H::PointerButton { button: Button::Left, down: true }).await?;
    s.send(&C2H::PointerButton { button: Button::Left, down: false }).await?;
    s.send(&C2H::Key { keysym: 0x61, down: true }).await?;
    s.send(&C2H::Key { keysym: 0x61, down: false }).await?;
    // Second monitor sits at x=320 on the host desktop.
    s.send(&C2H::SelectMonitor { index: 1 }).await?;
    s.send(&C2H::PointerMove { x: 5, y: 5 }).await?;
    // Out of range positions are clamped to the monitor.
    s.send(&C2H::PointerMove { x: 9999, y: -50 }).await?;
    let got = wait_input(&handle, 7).await;
    assert_eq!(
        got,
        vec![
            Recorded::Move(10, 20),
            Recorded::Button(Button::Left, true),
            Recorded::Button(Button::Left, false),
            Recorded::Key(0x61, true),
            Recorded::Key(0x61, false),
            Recorded::Move(325, 5),
            Recorded::Move(320 + 159, 0),
        ]
    );

    s.send(&C2H::ClipboardSet { text: "hello from laptop".into() }).await?;
    assert_eq!(s.clipboard_get().await?, "hello from laptop");

    let to_send = tmp.path().join("notes.txt");
    std::fs::write(&to_send, b"some notes")?;
    let (stored, size) = s.send_file(&to_send).await?;
    assert_eq!((stored.as_str(), size), ("notes.txt", 10));
    let policy = desk.policy()?;
    assert_eq!(std::fs::read(policy.inbox.join("notes.txt"))?, b"some notes");

    std::fs::write(policy.outbox.join("report.csv"), b"a,b\n1,2\n")?;
    assert_eq!(s.list_files().await?, vec![("report.csv".to_string(), 8)]);
    let dl = tmp.path().join("downloads");
    std::fs::create_dir(&dl)?;
    let got_path = s.get_file("report.csv", &dl).await?;
    assert_eq!(std::fs::read(got_path)?, b"a,b\n1,2\n");
    // A path instead of a name is refused, and the session stays up.
    assert!(s.get_file("../desk/device.key", &dl).await.is_err());
    assert_eq!(s.clipboard_get().await?, "hello from laptop");
    assert_eq!(
        handle.indicator.lock().unwrap().clone(),
        vec!["show: otherhand session: laptop (view,input,clipboard,files_to_host,files_from_host)".to_string()],
        "the host shows that a session is on"
    );
    s.close().await;
    for _ in 0..50 {
        if handle.indicator.lock().unwrap().len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(handle.indicator.lock().unwrap().last().map(String::as_str), Some("hide"), "and stops showing it after");

    // --- The tablet asks for everything but gets only what the roster allows.
    let t = connect(&tablet, "desk", &addrs, Perms::all()).await?;
    assert_eq!(t.granted, Perms::VIEW);
    let before = handle.input.lock().unwrap().len();
    t.send(&C2H::PointerMove { x: 1, y: 1 }).await?;
    match t.next_event(Duration::from_secs(5)).await? {
        H2C::Closing { reason } => assert!(reason.contains("pointer_move"), "{reason}"),
        other => panic!("expected Closing, got {other:?}"),
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(handle.input.lock().unwrap().len(), before, "no input reached the host");
    t.close().await;

    // --- A device that never joined is refused by the host.
    let stranger = home(tmp.path(), "stranger");
    stranger.init(&info("stranger", false, true))?;
    let ep = endpoint::bind(stranger.device_key()?, vec![], &NetOptions::default()).await?;
    let desk_id = desk.device_key()?.public();
    let conn = ep.connect(endpoint::dial_addr(desk_id, &addrs, None)?, names::ALPN_SESSION).await?;
    let (mut send, mut recv) = conn.open_bi().await?;
    write_msg(&mut send, &C2H::Hello { client_name: "x".into(), request: Perms::all(), roster: None }).await?;
    let reply: H2C = read_msg(&mut recv, MAX_CONTROL).await?.unwrap();
    assert!(matches!(reply, H2C::Denied { .. }), "{reply:?}");
    ep.close().await;

    // --- A roster signed by someone else is refused too.
    let fake_owner = rd_core::SecretKey::generate();
    let mut fake = rd_core::roster::Roster::new(fake_owner.public());
    fake.version = 99;
    fake.upsert(rd_core::roster::RosterDevice {
        id: stranger.device_key()?.public(),
        name: "stranger".into(),
        roles: rd_core::roster::Roles { host: false, controller: true },
        perms: Perms::all(),
    })?;
    let fake_signed = fake.sign_next(&fake_owner)?;
    let ep = endpoint::bind(stranger.device_key()?, vec![], &NetOptions::default()).await?;
    let conn = ep.connect(endpoint::dial_addr(desk_id, &addrs, None)?, names::ALPN_SESSION).await?;
    let (mut send, mut recv) = conn.open_bi().await?;
    write_msg(&mut send, &C2H::Hello { client_name: "x".into(), request: Perms::all(), roster: Some(fake_signed) }).await?;
    let reply: H2C = read_msg(&mut recv, MAX_CONTROL).await?.unwrap();
    assert!(matches!(reply, H2C::Denied { .. }), "{reply:?}");
    ep.close().await;

    // --- Removing the tablet: the laptop signs v5 and its next session spreads it.
    let (name, v) = rd_net::mesh::remove_member(&laptop, &tablet_id)?;
    assert_eq!((name.as_str(), v), ("tablet", 5));
    let s = connect(&laptop, "desk", &addrs, Perms::VIEW).await?;
    s.close().await;
    assert_eq!(desk.roster()?.unwrap().version, 5);
    // The tablet still holds the old roster, which lists it. The desk has v5 and refuses.
    let err = connect(&tablet, "desk", &addrs, Perms::VIEW).await.err().expect("tablet must be refused");
    assert!(err.to_string().contains("refused"), "{err:#}");

    // --- The audit log verifies and recorded what happened.
    let entries = audit::verify(&desk.audit_path(), &desk_id)?;
    let has = |f: &dyn Fn(&Event) -> bool| entries.iter().any(|e| f(&e.event));
    assert!(has(&|e| matches!(e, Event::SessionStarted { name, .. } if name == "laptop")));
    assert!(has(&|e| matches!(e, Event::FileReceived { name, size: 10, .. } if name == "notes.txt")));
    assert!(has(&|e| matches!(e, Event::FileSent { name, .. } if name == "report.csv")));
    assert!(has(&|e| matches!(e, Event::PermissionDenied { kind, .. } if kind == "pointer_move")));
    assert!(has(&|e| matches!(e, Event::RosterUpdated { version: 5, .. })));
    assert!(has(&|e| matches!(e, Event::SessionRejected { .. })));
    let first_entries = audit::verify(&laptop.audit_path(), &laptop.device_key()?.public())?;
    assert!(first_entries.iter().any(|e| matches!(&e.event, Event::MemberAdded { name, .. } if name == "desk")));

    running.stop().await;
    first.stop().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn session_through_the_networks_relay() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let laptop = home(tmp.path(), "laptop");
    let desk = home(tmp.path(), "desk");
    laptop.init_owner(&info("laptop", false, true))?;
    desk.init(&info("desk", true, true))?;
    random_port(&desk);
    random_port(&laptop);
    let first = start_node(&laptop, None, local_net()).await;
    join_ok(&laptop, &first, &desk).await;

    // The relay serves only members of the network.
    let relay = rd_net::relay::start(&laptop, "127.0.0.1:0".parse()?).await?;
    let relay_only = NetOptions { relay: Some(relay.url.clone()), bind: vec![], relay_only: true, ..NetOptions::default() };

    let handle = TestHandle::default();
    let running = start_node(&desk, Some(handle.clone()), relay_only.clone()).await;
    // Give the host a moment to register with its home relay.
    tokio::time::sleep(Duration::from_millis(500)).await;

    let mut s = ctrl::connect(
        &laptop,
        "desk",
        ConnectOptions::new(relay_only.clone(), vec![], Perms::VIEW | Perms::INPUT),
    )
    .await?;
    assert_eq!(s.via, rd_core::mesh::Via::Relay, "this session went through the relay");
    let pic = s.wait_for_picture(Duration::from_secs(15)).await?;
    assert_eq!(pic.width, test_backend::WIDTH);
    s.send(&C2H::PointerMove { x: 3, y: 4 }).await?;
    assert_eq!(wait_input(&handle, 1).await, vec![Recorded::Move(3, 4)]);
    s.close().await;

    // A device outside the network cannot even use the relay.
    let stranger = home(tmp.path(), "stranger");
    stranger.init(&info("stranger", false, true))?;
    let ep = endpoint::bind(stranger.device_key()?, vec![], &relay_only).await?;
    let desk_id = desk.device_key()?.public();
    let attempt = tokio::time::timeout(
        Duration::from_secs(5),
        ep.connect(endpoint::dial_addr(desk_id, &[], Some(&relay.url))?, names::ALPN_SESSION),
    )
    .await;
    assert!(!matches!(attempt, Ok(Ok(_))), "stranger got through the relay");
    ep.close().await;

    running.stop().await;
    first.stop().await;
    relay.server.shutdown().await.ok();
    Ok(())
}

/// A host that cannot open its screen (on a Mac: Screen Recording is off) must tell the controller why, in
/// its own words, and one Connect is one attempt: nothing retries by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_host_that_cannot_open_its_screen_says_why() -> Result<()> {
    use rd_core::store::Home;
    use rd_net::host::{self, HostOptions, PlatformFactory};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    let tmp = tempfile::tempdir()?;
    let laptop = home(tmp.path(), "laptop");
    let mac = home(tmp.path(), "mac");
    laptop.init_owner(&info("laptop", false, true))?;
    mac.init(&info("mac", true, true))?;
    random_port(&mac);
    random_port(&laptop);
    let first = start_node(&laptop, None, local_net()).await;
    join_ok(&laptop, &first, &mac).await;

    let tries = Arc::new(AtomicUsize::new(0));
    let t2 = tries.clone();
    let factory: PlatformFactory = Arc::new(move || {
        t2.fetch_add(1, SeqCst);
        anyhow::bail!("otherhand is not allowed to see this Mac's screen yet. Turn on Screen Recording for otherhand on the Mac.")
    });
    let running = host::start(
        Home { dir: mac.dir.clone() },
        HostOptions { net: local_net(), platform: Some(factory), approver: None, mesh: rd_net::mesh::Mesh::new() },
    )
    .await?;
    // Several ways in at once (loopback on both address families plus every address it lists), as a real
    // device has (LAN, Tailscale, IPv6): the host must still see exactly one connection.
    let mut addrs = loopback(&running.addrs);
    if let Some(port) = addrs.iter().filter_map(|a| a.parse::<std::net::SocketAddr>().ok()).map(|a| a.port()).next() {
        addrs.push(format!("[::1]:{port}"));
    }

    let err = connect(&laptop, "mac", &addrs, Perms::all()).await.err().expect("the host cannot open its screen").to_string();
    assert!(err.contains("refused the session"), "got: {err}");
    assert!(err.contains("Turn on Screen Recording"), "the controller must see the host's own words, got: {err}");
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(tries.load(SeqCst), 1, "one Connect is one attempt on the host");
    Ok(())
}
