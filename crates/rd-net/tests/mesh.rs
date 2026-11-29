//! The network itself, over real QUIC connections on this machine: starting it, joining with one
//! code, members finding each other without the first device, removing a member, the key backup.

mod common;

use anyhow::Result;
use common::*;
use rd_core::audit;
use rd_core::keybackup;
use rd_core::mesh::Via;
use rd_core::names;
use rd_core::proto::{Mesh as MeshMsg, Pair};
use rd_core::wire::{MAX_PRE_AUTH, read_msg, write_msg};
use rd_core::Perms;
use rd_net::{NetOptions, endpoint};
use rd_platform::test_backend::TestHandle;
use std::sync::atomic::Ordering::SeqCst;
use std::time::Duration;

fn roster_has(h: &rd_core::store::Home, id: &rd_core::PublicKey) -> bool {
    h.roster().ok().flatten().is_some_and(|r| r.device(id).is_some())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn members_find_each_other_and_a_removed_member_is_refused_everywhere() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let a = home(tmp.path(), "alpha");
    let b = home(tmp.path(), "bravo");
    let c = home(tmp.path(), "charlie");
    a.init_owner(&info("alpha", true, true))?;
    b.init(&info("bravo", true, true))?;
    c.init(&info("charlie", true, true))?;
    for h in [&a, &b, &c] {
        random_port(h);
    }

    // Start the network: alpha is the first member and runs its node.
    let ha = TestHandle::default();
    let na = start_node(&a, Some(ha.clone()), local_net()).await;
    let b_id = b.device_key()?.public();
    let c_id = c.device_key()?.public();
    let a_id = a.device_key()?.public();
    assert_eq!(a.roster()?.unwrap().version, 1);

    // Bravo and charlie each join with one code, from the first device only.
    let joined_b = join_ok(&a, &na, &b).await;
    assert_eq!(joined_b.inviter_name, "alpha");
    assert_eq!(joined_b.name, "bravo");
    let joined_c = join_ok(&a, &na, &c).await;
    assert_eq!(joined_c.roster_version, 3);
    assert!(b.is_mesh() && c.is_mesh());
    assert!(!roster_has(&b, &c_id), "bravo has not heard of charlie yet: it joined before charlie did");

    // Both start their nodes. Nobody tells bravo about charlie except the other members.
    let hb = TestHandle::default();
    let hc = TestHandle::default();
    let nb = start_node(&b, Some(hb.clone()), local_net()).await;
    let nc = start_node(&c, Some(hc.clone()), local_net()).await;
    until(&[&na, &nb, &nc], "bravo learns that charlie joined", || roster_has(&b, &c_id)).await;
    until(&[&na, &nb, &nc], "everyone knows everyone's address", || {
        [&a, &b, &c].iter().all(|h| h.records().len() == 3)
    })
    .await;

    // Everyone sees everyone online.
    until(&[&na, &nb, &nc], "all online", || {
        let pa = na.mesh.snapshot();
        let pb = nb.mesh.snapshot();
        let pc = nc.mesh.snapshot();
        pa.len() == 2 && pb.len() == 2 && pc.len() == 2 && [&pa, &pb, &pc].iter().all(|m| m.values().all(|p| p.online))
    })
    .await;
    // Same machine: the path is a straight one. Which address wins (the local one or this machine's
    // Tailscale one) is not what this test is about, so either is accepted; only a relay or no path fails.
    let via = nb.mesh.presence(&c_id).unwrap().via;
    assert!(matches!(via, Via::Direct | Via::Tailscale), "same machine: a straight path, got {via:?}");

    // Charlie controls bravo with no address typed in: the members told each other.
    let mut s = connect(&c, "bravo", &[], Perms::VIEW | Perms::INPUT).await?;
    assert_eq!(s.host_name, "bravo");
    s.wait_for_picture(Duration::from_secs(10)).await?;
    // And bravo controls alpha.
    let s2 = connect(&b, "alpha", &[], Perms::VIEW).await?;
    s2.close().await;

    // Alpha removes charlie. Bravo hears it from alpha, not from charlie, and closes the open session.
    let (name, v) = rd_net::mesh::remove_member(&a, &c_id)?;
    assert_eq!((name.as_str(), v), ("charlie", 4));
    na.mesh.poke();
    until(&[&na, &nb], "bravo learns that charlie was removed", || !roster_has(&b, &c_id)).await;
    let closed = tokio::time::timeout(Duration::from_secs(10), s.conn.closed()).await;
    assert!(closed.is_ok(), "charlie's open session on bravo was closed when it was removed");
    drop(s);

    // Charlie is refused by every member, for a session and for the network's own protocol.
    for target in ["alpha", "bravo"] {
        let err = connect(&c, target, &[], Perms::VIEW).await.err().expect("removed device must be refused");
        assert!(err.to_string().contains("refused") || err.to_string().contains("not allowed"), "{target}: {err:#}");
    }
    until(&[&nc], "charlie finds out nobody accepts it", || {
        let p = nc.mesh.snapshot();
        !p.is_empty() && p.values().all(|x| x.refused && !x.online)
    })
    .await;
    // Bravo and alpha still work with each other.
    let s3 = connect(&b, "alpha", &[], Perms::VIEW).await?;
    s3.close().await;
    assert!(!roster_has(&a, &c_id) && !roster_has(&b, &c_id));
    assert!(a.records().iter().all(|r| r.id != c_id), "charlie's address is dropped everywhere");
    let _ = (a_id, b_id);

    // The first device's log records who joined and who was removed.
    let entries = audit::verify(&a.audit_path(), &a.device_key()?.public())?;
    assert!(entries.iter().any(|e| matches!(&e.event, audit::Event::MemberAdded { name, .. } if name == "charlie")));

    for n in [nb, nc, na] {
        n.stop().await;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_devices_show_the_same_words_and_the_first_sees_the_new_name() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let a = home(tmp.path(), "alpha");
    let b = home(tmp.path(), "bravo");
    a.init_owner(&info("alpha", true, true))?;
    b.init(&info("bravo", true, true))?;
    random_port(&a);
    let na = start_node(&a, None, local_net()).await;
    let code = invite(&a, &na);
    assert!(na.mesh.invite_left().is_some());
    let (r, seen) = join_with(&na, &b, &code, true, true).await;
    r?;
    let o = seen.first_words.lock().unwrap().clone().expect("the first device showed words");
    let n = seen.new_words.lock().unwrap().clone().expect("the new device showed words");
    assert_eq!(o, n, "both screens show the same four words");
    assert_eq!(o.split_whitespace().count(), 4);
    assert_eq!(seen.first_name.lock().unwrap().as_deref(), Some("bravo"), "the first device is told who is joining");
    assert!(seen.first_saw_other.load(SeqCst), "the new device's words were already up when the first device was asked");
    assert!(seen.new_saw_other.load(SeqCst), "the first device's words were already up when the new device was asked");
    assert_eq!(b.roster()?.unwrap().version, 2);
    assert_eq!(a.roster()?.unwrap().version, 2);
    assert_eq!(b.pinned_owner()?, a.pinned_owner()?);
    assert!(na.mesh.invite_left().is_none(), "the code was used up");
    na.stop().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_code_works_once_and_a_wrong_secret_uses_it_up() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let a = home(tmp.path(), "alpha");
    let b = home(tmp.path(), "bravo");
    let c = home(tmp.path(), "charlie");
    a.init_owner(&info("alpha", true, true))?;
    b.init(&info("bravo", true, true))?;
    c.init(&info("charlie", true, true))?;
    random_port(&a);
    let na = start_node(&a, None, local_net()).await;

    // A thief who has the address but guesses the secret: it fails, and the real code is now used up.
    let code = invite(&a, &na);
    let mut guess = code.clone();
    guess.secret = [9, 9, 9, 9, 9, 9];
    let (r, seen) = join_with(&na, &b, &guess, true, true).await;
    let err = r.err().expect("a wrong secret must fail");
    assert!(format!("{err:#}").contains("wrong") || format!("{err:#}").contains("code"), "{err:#}");
    assert!(seen.first_words.lock().unwrap().is_none() && seen.new_words.lock().unwrap().is_none(), "no check words for a wrong secret");
    assert!(b.roster()?.is_none() && a.roster()?.unwrap().version == 1, "nothing was added or stored");
    let (r, _) = join_with(&na, &c, &code, true, true).await;
    assert!(r.is_err(), "the real code no longer works: a thief's try used it up");
    assert!(c.roster()?.is_none());

    // A fresh code works, once.
    let code2 = invite(&a, &na);
    let (r, _) = join_with(&na, &c, &code2, true, true).await;
    r?;
    let (r, _) = join_with(&na, &b, &code2, true, true).await;
    assert!(r.is_err(), "a code cannot be used twice");
    assert!(!roster_has(&a, &b.device_key()?.public()));
    // The failed tries are in the first device's log.
    let entries = audit::verify(&a.audit_path(), &a.device_key()?.public())?;
    assert!(entries.iter().any(|e| matches!(e.event, audit::Event::PairingFailed { .. })));
    na.stop().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn saying_no_on_either_side_adds_nothing() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let a = home(tmp.path(), "alpha");
    let b = home(tmp.path(), "bravo");
    a.init_owner(&info("alpha", true, true))?;
    b.init(&info("bravo", true, true))?;
    random_port(&a);
    let na = start_node(&a, None, local_net()).await;

    let code = invite(&a, &na);
    let (r, seen) = join_with(&na, &b, &code, false, true).await;
    r.err().expect("the first device said no");
    assert!(seen.new_words.lock().unwrap().is_some(), "the new device was asked too");
    assert!(b.roster()?.is_none() && a.roster()?.unwrap().version == 1);

    let code = invite(&a, &na);
    let (r, seen) = join_with(&na, &b, &code, true, false).await;
    let err = r.err().expect("the new device said no");
    assert!(seen.first_words.lock().unwrap().is_some(), "the first device was asked too");
    assert!(format!("{err:#}").contains("check words") || format!("{err:#}").contains("refused"), "{err:#}");
    assert!(b.roster()?.is_none(), "the new device stored nothing");
    assert_eq!(a.roster()?.unwrap().version, 1, "the first device signed and stored nothing");
    na.stop().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_connection_that_sends_nothing_does_not_use_up_the_invitation() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let a = home(tmp.path(), "alpha");
    let b = home(tmp.path(), "bravo");
    let stranger = home(tmp.path(), "stranger");
    a.init_owner(&info("alpha", true, true))?;
    b.init(&info("bravo", true, true))?;
    stranger.init(&info("stranger", false, true))?;
    random_port(&a);
    let na = start_node(&a, None, local_net()).await;
    let code = invite(&a, &na);

    // Someone who can reach the port connects and goes away.
    let ep = endpoint::bind(stranger.device_key()?, vec![], &NetOptions::default()).await?;
    let addrs: Vec<String> = code.addrs.iter().map(|x| x.to_string()).collect();
    let conn = ep.connect(endpoint::dial_addr(code.id, &addrs, None)?, names::ALPN_JOIN).await?;
    conn.close(0u32.into(), b"bye");
    tokio::time::sleep(Duration::from_millis(400)).await;
    ep.close().await;
    assert!(na.mesh.invite_left().is_some(), "the invitation is still open");
    let (r, _) = join_with(&na, &b, &code, true, true).await;
    r?;
    na.stop().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stranger_gets_nothing_from_the_network_protocol() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let a = home(tmp.path(), "alpha");
    let stranger = home(tmp.path(), "stranger");
    a.init_owner(&info("alpha", true, true))?;
    stranger.init(&info("stranger", false, true))?;
    random_port(&a);
    let na = start_node(&a, None, local_net()).await;

    let ep = endpoint::bind(stranger.device_key()?, vec![], &NetOptions::default()).await?;
    let addrs = loopback(&na.addrs);
    let conn = ep.connect(endpoint::dial_addr(a.device_key()?.public(), &addrs, None)?, names::ALPN_MESH).await?;
    let (mut send, mut recv) = conn.open_bi().await?;
    write_msg(&mut send, &MeshMsg::Sync { roster: None, records: vec![] }).await?;
    send.finish()?;
    let reply = read_msg::<_, MeshMsg>(&mut recv, MAX_PRE_AUTH).await;
    assert!(!matches!(reply, Ok(Some(_))), "a stranger received a roster or records: {reply:?}");
    assert!(conn.close_reason().is_some() || reply.is_err() || matches!(reply, Ok(None)));
    ep.close().await;

    // A join attempt with no invitation open is turned away too.
    let ep = endpoint::bind(stranger.device_key()?, vec![], &NetOptions::default()).await?;
    let conn = ep.connect(endpoint::dial_addr(a.device_key()?.public(), &addrs, None)?, names::ALPN_JOIN).await?;
    let (mut send, mut recv) = conn.open_bi().await?;
    write_msg(&mut send, &Pair::Spake { msg: vec![0; 33] }).await?;
    let reply = read_msg::<_, Pair>(&mut recv, MAX_PRE_AUTH).await;
    assert!(!matches!(reply, Ok(Some(_))), "{reply:?}");
    ep.close().await;
    na.stop().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_network_key_backup_lets_another_member_take_over() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let a = home(tmp.path(), "alpha");
    let b = home(tmp.path(), "bravo");
    let c = home(tmp.path(), "charlie");
    a.init_owner(&info("alpha", true, true))?;
    b.init(&info("bravo", true, true))?;
    c.init(&info("charlie", true, true))?;
    random_port(&a);
    random_port(&b);
    let na = start_node(&a, None, local_net()).await;
    join_ok(&a, &na, &b).await;
    join_ok(&a, &na, &c).await;

    // Only the key holder can add or remove, and bravo cannot invite.
    assert!(!b.has_owner_key());
    let b_id = b.device_key()?.public();
    let a_id = a.device_key()?.public();
    assert!(rd_net::mesh::remove_member(&b, &a_id).is_err(), "a member without the key cannot remove anyone");
    let nb = start_node(&b, None, local_net()).await;
    assert!(nb.mesh.open_invite(&b, b_id, &[], None).is_err(), "a member without the key cannot invite");

    // The backup: made on alpha, protected by a passphrase.
    let backup = keybackup::seal_with(&a.owner_key()?, "a long passphrase here", 1000)?;
    assert!(keybackup::open(&backup, "not the passphrase!").is_err());
    // Alpha is lost. Bravo restores the key and now removes alpha and charlie can be added/removed from bravo.
    na.stop().await;
    let key = keybackup::open(&backup, "a long passphrase here")?;
    b.restore_owner_key(&key)?;
    assert!(b.has_owner_key());
    assert!(b.restore_owner_key(&key).is_err(), "already holds it");
    let stranger = home(tmp.path(), "stranger");
    stranger.init(&info("stranger", false, true))?;
    assert!(stranger.restore_owner_key(&key).is_err(), "a device outside the network cannot take the key");
    let (name, _) = rd_net::mesh::remove_member(&b, &a_id)?;
    assert_eq!(name, "alpha", "the lost device is removed by the new key holder");
    // A backup of another network does not fit.
    let other = rd_core::SecretKey::generate();
    assert!(c.restore_owner_key(&other).is_err());
    nb.stop().await;
    Ok(())
}
