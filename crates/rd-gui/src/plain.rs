//! Words for things that go wrong. Every failure the person can meet (joining, connecting, the
//! network not starting, a refusal from the other computer) goes through [`explain`], so the screen
//! says what happened and what to do, and the raw text stays available as small print only.

/// What happened, what to do about it, and the original text for the log or a bug report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plain {
    pub what: String,
    pub fix: String,
    pub detail: String,
}

impl Plain {
    pub fn new(what: impl Into<String>, fix: impl Into<String>) -> Plain {
        Plain { what: what.into(), fix: fix.into(), detail: String::new() }
    }
    pub fn with_detail(mut self, d: impl Into<String>) -> Plain {
        self.detail = d.into();
        self
    }
    /// One line for places with no room for the two parts.
    pub fn line(&self) -> String {
        if self.fix.is_empty() { self.what.clone() } else { format!("{} {}", self.what, self.fix) }
    }
}

impl std::fmt::Display for Plain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.line())
    }
}

/// Where the failure happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Where {
    /// Joining a network with a code (the new device).
    Join,
    /// Opening a code for a new device (the first device).
    Invite,
    /// Connecting to another device.
    Connect,
    /// Going on the network at start.
    Network,
    /// Anything else (settings, backups).
    Other,
}

fn has(s: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| s.contains(n))
}

/// Pick the other computer's name out of "<name> refused the session: ..." style text.
fn name_before<'a>(raw: &'a str, marker: &str) -> Option<&'a str> {
    let i = raw.find(marker)?;
    let head = raw[..i].trim();
    let head = head.rsplit(": ").next().unwrap_or(head);
    (!head.is_empty() && head.chars().count() <= 40).then_some(head)
}

pub fn explain(raw: &str, at: Where, device: Option<&str>) -> Plain {
    let raw = raw.trim();
    let low = raw.to_lowercase();
    let who = device.map(str::to_string).or_else(|| name_before(raw, " refused the session").map(str::to_string)).unwrap_or_else(|| "The other computer".into());
    let detail = raw.to_string();
    let p = |what: String, fix: &str| Plain::new(what, fix).with_detail(detail.clone());

    // ---- on the first device, about a device that is joining -------------------------------------
    if at == Where::Invite {
        if has(&low, &["wrong code", "wrong or used", "code did not match"]) {
            return p(
                "Someone tried to join with a wrong or used-up code. Nothing was added.".into(),
                "If that was you on the other device, press New code here and paste the new code there.",
            );
        }
        if has(&low, &["new device refused", "new device ended", "did not confirm", "answer failed", "new device stopped"]) {
            return p("The new device stopped the join. Nothing was added.".into(), "Press New code and try again.");
        }
    }

    // ---- the other computer said no, with its own words -----------------------------------------
    if let Some(i) = low.find("refused the session: ") {
        let reason = raw[i + "refused the session: ".len()..].trim();
        let rl = reason.to_lowercase();
        if rl.contains("screen") && rl.contains("not allowed") {
            return p(
                format!("{who} cannot show its screen yet: macOS has not been told to allow otherhand."),
                &format!("At {who}, open otherhand. Its \"Get this Mac ready\" list shows the switch to turn on, one click opens the right page. Then press Connect again."),
            );
        }
        if rl.contains("not approved") {
            return p(
                format!("Nobody at {who} pressed Allow in time."),
                &format!("Press Connect again and ask whoever is at {who} to click Allow. To skip the question, open otherhand on {who} and choose \"Connect without asking\"."),
            );
        }
        if rl.contains("not allowed") {
            return p(
                format!("{who} does not accept this device."),
                "It was probably removed from the network. Ask whoever runs the first device. To start over, join again with a new code.",
            );
        }
        return p(format!("{who} said no: {reason}."), "Fix what it says there, then press Connect again.");
    }
    if has(&low, &["closed the connection without saying why", "closed by peer", "connection lost", "connection closed", "application closed"]) {
        return p(
            format!("{who} closed the connection."),
            "Usually otherhand there was closed or restarted just now. Check that otherhand is open on it, then press Connect again.",
        );
    }

    // ---- reaching the other computer ------------------------------------------------------------
    if at == Where::Join && has(&low, &["timed out", "could not reach", "nothing was sent"]) {
        return p(
            "Could not reach the first device.".into(),
            "Check that it is on, with otherhand open, and on the same Wi-Fi or Tailscale as this one. The code lasts ten minutes: if it is older, ask for a new one.",
        );
    }
    if has(&low, &["timed out reaching", "could not reach", "timed out"]) {
        return p(
            format!("Could not reach {}.", if device.is_some() || who != "The other computer" { who.as_str() } else { "that computer" }),
            "Check that it is on with otherhand open, and that both computers are online. Devices in different places need Tailscale or a relay (Network settings).",
        );
    }
    if low.contains("no reply from the host") {
        return p(format!("{who} stopped answering."), "Its network may have dropped, or the computer went to sleep. Press Connect again.");
    }
    if low.contains("no picture arrived") {
        return p(
            format!("{who} accepted the connection but sent no picture."),
            &format!("On a Mac, Screen Recording may still be off: open otherhand at {who} and follow its \"Get this Mac ready\" list."),
        );
    }
    if low.contains("this device cannot be controlled") {
        return p(format!("{who} cannot be controlled."), "That device only keeps the network up to date. Use Connect on a Mac or a Windows PC.");
    }
    if has(&low, &["no device called", "not a member"]) {
        return p("That device is no longer in the list.".into(), "Press Connect on a device that is shown. If it should be there, ask the first device to add it again.");
    }
    if low.contains("removed from the network") {
        return p("This device was removed from the network.".into(), "Join again with a new code from the first device.");
    }
    if has(&low, &["no roster yet", "pair it first"]) {
        return p("This device has not joined a network yet.".into(), "Open otherhand and choose Start my network or Join a network.");
    }

    // ---- joining with a code --------------------------------------------------------------------
    if has(&low, &["not a otherhand join code", "the code is damaged", "damaged"]) {
        return p(
            "That does not look like a otherhand code.".into(),
            "On the first device press Add a device, press Copy code, then paste the whole code here. It starts with otherhand-join-1:",
        );
    }
    if has(&low, &["check words did not match", "joining cancelled"]) {
        return p(
            "Cancelled: the four words did not match, or one side pressed No.".into(),
            "Nothing was added. Start again with a new code. If the words really differed, someone may be in the middle: do not use that network connection.",
        );
    }
    if has(&low, &["wrong code", "used-up code", "wrong or used", "code did not match", "did not accept the check words", "ended the join", "first device closed the connection"]) {
        return p(
            "The first device turned the code down: it was already used, it has run out (ten minutes), or it was cancelled.".into(),
            "On the first device press Add a device again, copy the new code and paste it here.",
        );
    }
    if has(&low, &["the first device refused", "the first device stopped", "the new device refused", "the new device ended", "the other device stopped"]) {
        return p("The other device stopped the join.".into(), "Start again with a new code from the first device.");
    }
    if at == Where::Invite && has(&low, &["not on the network yet"]) {
        return p("This device is still getting on the network.".into(), "Wait a few seconds and press Add a device again.");
    }

    // ---- this computer's own network ------------------------------------------------------------
    if has(&low, &["address already in use", "address in use", "only one usage of each socket", "os error 10048", "os error 98", "os error 48"]) {
        return p(
            "otherhand's network port is already taken.".into(),
            "Another copy of otherhand is probably open on this computer. Close it (or restart the computer), then open otherhand again.",
        );
    }
    if has(&low, &["os error 10013", "code: 10013", "permissiondenied", "permission denied", "os error 13", "forbidden by its access permissions"]) {
        return p(
            "This computer's firewall or security software is blocking otherhand from the network.".into(),
            "Use the \"Allow otherhand through the firewall\" step in the list on the main window, then restart otherhand.",
        );
    }
    if has(&low, &["could not open the network endpoint", "bind "]) {
        return p("otherhand could not start its network connection on this computer.".into(), "Check that the computer is online, then close and reopen otherhand. If it repeats, send the log file (path at the bottom of the main window).");
    }
    if has(&low, &["network is unreachable", "no route to host", "os error 101", "os error 51", "os error 10051"]) {
        return p("This computer is not on a network right now.".into(), "Connect to Wi-Fi or a cable, then try again.");
    }
    if low.contains("connection refused") || low.contains("os error 61") || low.contains("os error 10061") {
        return p("The other computer is on, but otherhand is not open there.".into(), "Open otherhand on it, then try again.");
    }
    if has(&low, &["passphrase"]) {
        return Plain::new(raw.to_string(), "").with_detail(detail);
    }

    // ---- anything else: say so honestly, keep the original text -----------------------------------
    let what = match at {
        Where::Join => "Joining did not work.",
        Where::Invite => "Could not make a code.",
        Where::Connect => "The connection did not work.",
        Where::Network => "This device could not get on the network.",
        Where::Other => "That did not work.",
    };
    p(what.into(), "Try once more. If it repeats, send the log file: its path is at the bottom of the main window.")
}

/// Find a otherhand code in whatever was pasted: a code with spaces or line breaks from a mail
/// program, quotes around it, text before or after it. `valid` says whether a candidate really is a
/// code (the real decoder), so words after a code that happen to be letters are not swallowed.
pub fn extract_code_with(text: &str, valid: impl Fn(&str) -> bool) -> Option<String> {
    const PREFIX: &str = "otherhand-join-1:";
    let i = text.find(PREFIX)?;
    let mut tokens: Vec<String> = Vec::new();
    for tok in text[i + PREFIX.len()..].split(|c: char| c.is_whitespace() || c == '\u{200b}') {
        if tok.is_empty() {
            continue;
        }
        let alnum: String = tok.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        let whole = alnum.len() == tok.len();
        if !alnum.is_empty() {
            tokens.push(alnum);
        }
        if !whole {
            break;
        }
    }
    let mut body = String::new();
    for t in &tokens {
        body.push_str(t);
        let cand = format!("{PREFIX}{body}");
        if valid(&cand) {
            return Some(cand);
        }
    }
    // Nothing decodes: hand back the first run so the screen can say the code is damaged.
    let first = tokens.first()?;
    (first.len() >= 8).then(|| format!("{PREFIX}{first}"))
}

pub fn extract_code(text: &str) -> Option<String> {
    extract_code_with(text, |c| rd_net::join::JoinCode::decode(c).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owners_raw_text_never_reaches_the_screen_alone() {
        let p = explain("3E-PC closed the connection without saying why (closed by peer: 0)", Where::Connect, Some("Mac"));
        assert!(!p.what.contains("closed by peer"), "{p:?}");
        assert!(p.what.contains("Mac"));
        assert!(!p.fix.is_empty());
        assert!(p.detail.contains("closed by peer"), "the raw text is kept as small print");
        let p = explain("connection lost: closed by peer: 0", Where::Connect, None);
        assert!(!p.what.contains("peer"));
    }

    #[test]
    fn a_mac_refusal_for_the_screen_says_what_to_switch_on_and_where() {
        let p = explain(
            "Studio Mac refused the session: otherhand is not allowed to see this Mac's screen yet. On this Mac open System Settings > Privacy & Security > Screen & System Audio Recording, then switch otherhand on.",
            Where::Connect,
            None,
        );
        assert!(p.what.contains("Studio Mac"), "{p:?}");
        assert!(p.fix.contains("Get this Mac ready"));
    }

    #[test]
    fn not_approved_and_not_allowed_are_told_apart() {
        let a = explain("Mac refused the session: not approved at the host", Where::Connect, Some("Mac"));
        assert!(a.what.contains("Allow"), "{a:?}");
        let b = explain("Mac refused the session: not allowed", Where::Connect, Some("Mac"));
        assert!(b.what.contains("does not accept"), "{b:?}");
    }

    #[test]
    fn join_failures_say_what_to_do_on_which_device() {
        let p = explain("could not reach the first device (is it open, and is the code still valid?)", Where::Join, None);
        assert!(p.fix.contains("first") || p.what.contains("first"));
        let p = explain("the first device closed the connection (wrong or used-up code?)", Where::Join, None);
        assert!(p.fix.contains("Add a device"));
        let p = explain("this is not a otherhand join code", Where::Join, None);
        assert!(p.fix.contains("Copy code"));
    }

    #[test]
    fn the_first_device_hears_about_a_bad_join_from_its_own_side() {
        let p = explain("a device tried to join with the wrong code", Where::Invite, None);
        assert!(p.what.contains("Nothing was added"));
        assert!(p.fix.contains("New code"));
    }

    #[test]
    fn a_port_in_use_and_a_blocked_port_are_explained() {
        assert!(explain("bind 0.0.0.0:47110: Os { code: 10048, kind: AddrInUse, message: \"Only one usage of each socket address\" }", Where::Network, None).what.contains("port"));
        assert!(explain("Os { code: 10013, kind: PermissionDenied }", Where::Network, None).what.contains("firewall"));
    }

    #[test]
    fn nothing_falls_through_without_a_next_step() {
        for raw in ["weird", "", "unexpected reply Foo", "closed by peer: 0"] {
            for at in [Where::Join, Where::Invite, Where::Connect, Where::Network, Where::Other] {
                let p = explain(raw, at, None);
                assert!(!p.what.is_empty());
                assert!(!p.fix.is_empty(), "{raw:?} at {at:?} has a next step");
            }
        }
    }

    #[test]
    fn a_pasted_code_is_found_in_mail_noise() {
        let code = "otherhand-join-1:ABCDEFGHIJKLMNOPQRSTUVWXYZ234567ABCDEFGH";
        let ok = |c: &str| c.len() == code.len();
        let x = |t: &str| extract_code_with(t, ok);
        assert_eq!(x(code).as_deref(), Some(code));
        assert_eq!(x(&format!("Here you go:\n\"{code}\"\nthanks")).as_deref(), Some(code));
        assert_eq!(x(&format!("{code}\nthanks a lot")).as_deref(), Some(code), "words after the code are not part of it");
        let broken = "otherhand-join-1:ABCDEFGHIJKLMNOPQRSTUVWX\n  YZ234567ABCDEFGH ";
        assert_eq!(x(broken).as_deref(), Some(code));
        assert_eq!(x("no code here"), None);
        assert_eq!(x("otherhand-join-1:ABC"), None);
    }
}
