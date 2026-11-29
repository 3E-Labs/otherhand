//! The real operating system behind `ready::Os`: macOS (permissions, code identity, install,
//! restart) and Windows (firewall rule, starting with Windows, install). Only standard commands that
//! every computer has (codesign, tccutil, ditto, xattr, open; netsh, reg, powershell). Nothing here
//! needs a Terminal from the person.
//!
//! Test aid: `OTHERHAND_INSTALL_DIR` replaces /Applications (and the Windows install folder), so the
//! install step can be tried without touching the real one.

use crate::ready::{FwState, InstallState, Kind, Os};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub struct RealOs {
    #[allow(dead_code)]
    pub home_dir: PathBuf,
}

/// Run a program with no window and no input; return (success, stdout + stderr).
#[allow(dead_code)]
fn run(prog: &str, args: &[&str]) -> (bool, String) {
    let mut c = Command::new(prog);
    c.args(args).stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    match c.output() {
        Ok(o) => {
            let mut t = String::from_utf8_lossy(&o.stdout).into_owned();
            t.push_str(&String::from_utf8_lossy(&o.stderr));
            (o.status.success(), t)
        }
        Err(e) => (false, e.to_string()),
    }
}

/// Windows: start the background program (no window) so this PC stays reachable after the window closes.
#[allow(dead_code)]
pub fn start_background() {
    #[cfg(windows)]
    if let Ok(exe) = std::env::current_exe() {
        use std::os::windows::process::CommandExt;
        let _ = Command::new(exe)
            .arg("--background")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000 | 0x0000_0008) // no window, detached
            .spawn();
    }
}

#[allow(dead_code)]
fn install_dir_override() -> Option<PathBuf> {
    std::env::var_os("OTHERHAND_INSTALL_DIR").map(PathBuf::from)
}

/// The `.app` folder this program runs from, if it is run from one.
#[allow(dead_code)]
pub fn bundle_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).map(Path::to_path_buf)
}

/// Pull `CFBundleIdentifier` out of an Info.plist (the app's own, written by the build).
pub fn plist_bundle_id(plist: &str) -> Option<String> {
    let i = plist.find("<key>CFBundleIdentifier</key>")?;
    let rest = &plist[i..];
    let a = rest.find("<string>")? + "<string>".len();
    let b = rest[a..].find("</string>")?;
    let id = rest[a..a + b].trim();
    (!id.is_empty()).then(|| id.to_string())
}

/// The line `codesign -d -r-` prints for the app's code identity.
pub fn parse_designated(out: &str) -> Option<String> {
    out.lines().find_map(|l| l.trim().strip_prefix("designated => ")).map(|s| s.trim().to_string())
}

#[cfg(target_os = "macos")]
impl RealOs {
    fn bundle_id(&self) -> String {
        bundle_path()
            .and_then(|b| std::fs::read_to_string(b.join("Contents/Info.plist")).ok())
            .and_then(|t| plist_bundle_id(&t))
            .unwrap_or_else(|| "com.eeestudios.otherhand".into())
    }

    fn app_dirs() -> Vec<PathBuf> {
        if let Some(d) = install_dir_override() {
            return vec![d];
        }
        let mut v = vec![PathBuf::from("/Applications")];
        if let Some(h) = std::env::var_os("HOME") {
            v.push(PathBuf::from(h).join("Applications"));
        }
        v
    }

    fn schedule_open(path: &Path) {
        // After this program has ended: open a new copy. The new one waits for this one's lock.
        let _ = Command::new("/bin/sh")
            .arg("-c")
            .arg("sleep 1.2; exec /usr/bin/open -n \"$1\"")
            .arg("otherhand-relaunch")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

#[cfg(target_os = "macos")]
impl Os for RealOs {
    fn perms(&self) -> Option<(bool, bool)> {
        let p = rd_platform::mac::permissions();
        Some((p.screen_recording, p.accessibility))
    }

    fn requirement(&self) -> Option<String> {
        let b = bundle_path()?;
        let (_, out) = run("/usr/bin/codesign", &["-d", "-r-", &b.to_string_lossy()]);
        parse_designated(&out)
    }

    fn reset(&self, k: Kind) -> Result<(), String> {
        let service = match k {
            Kind::Screen => "ScreenCapture",
            Kind::Accessibility => "Accessibility",
        };
        // Only this app's own entry: its bundle id, read from its own Info.plist.
        let (ok, out) = run("/usr/bin/tccutil", &["reset", service, &self.bundle_id()]);
        // macOS says "No such bundle identifier" when it has no entry for this app at all: nothing to clear.
        if ok || out.contains("No such bundle identifier") { Ok(()) } else { Err(out.trim().to_string()) }
    }

    fn request(&self, k: Kind) {
        match k {
            Kind::Screen => {
                rd_platform::mac::request_screen_recording();
            }
            Kind::Accessibility => {
                rd_platform::mac::request_accessibility();
            }
        }
    }

    fn open_pane(&self, k: Kind) {
        rd_platform::mac::open_settings(match k {
            Kind::Screen => rd_platform::mac::Pane::ScreenRecording,
            Kind::Accessibility => rd_platform::mac::Pane::Accessibility,
        });
    }

    fn trigger_local_network(&self) {
        // Talking to the local network is what makes macOS ask: a multicast hello (the same place
        // device discovery uses) and a broadcast one.
        if let Ok(s) = std::net::UdpSocket::bind("0.0.0.0:0") {
            let _ = s.set_broadcast(true);
            let _ = s.send_to(b"otherhand", "224.0.0.251:5353");
            let _ = s.send_to(b"otherhand", "255.255.255.255:47111");
        }
    }

    fn open_local_network_pane(&self) {
        let _ = Command::new("/usr/bin/open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_LocalNetwork")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }

    fn install_state(&self) -> InstallState {
        let Some(b) = bundle_path() else { return InstallState::NotApplicable };
        let s = b.to_string_lossy().to_string();
        let translocated = s.contains("/AppTranslocation/");
        if !translocated && Self::app_dirs().iter().any(|d| b.starts_with(d)) {
            return InstallState::Installed;
        }
        let nice = if translocated {
            "a temporary place macOS made".to_string()
        } else {
            b.parent().map(|p| p.display().to_string()).unwrap_or(s)
        };
        InstallState::NotInstalled { running_from: nice }
    }

    fn install(&self) -> Result<(), String> {
        let src = bundle_path().ok_or("otherhand is not running from an app folder")?;
        let name = src.file_name().ok_or("no app name")?.to_os_string();
        let mut last = String::from("no folder to install into");
        for dir in Self::app_dirs() {
            if std::fs::create_dir_all(&dir).is_err() {
                continue;
            }
            let dest = dir.join(&name);
            let tmp = dir.join(format!(".{}.new", name.to_string_lossy()));
            let _ = std::fs::remove_dir_all(&tmp);
            // ditto keeps the signature, the permissions and the execute bits.
            let (ok, out) = run("/usr/bin/ditto", &[&src.to_string_lossy(), &tmp.to_string_lossy()]);
            if !ok {
                last = format!("copying into {}: {}", dir.display(), out.trim());
                let _ = std::fs::remove_dir_all(&tmp);
                continue;
            }
            // The copy is the person's own now: the "downloaded from the internet" mark goes.
            let _ = run("/usr/bin/xattr", &["-dr", "com.apple.quarantine", &tmp.to_string_lossy()]);
            // An older copy that is running is asked to end first (only that exact program).
            let exe_old = dest.join("Contents/MacOS");
            let (_, pids) = run("/usr/bin/pgrep", &["-f", &exe_old.to_string_lossy()]);
            for pid in pids.split_whitespace().filter(|p| p.chars().all(|c| c.is_ascii_digit())) {
                if pid != std::process::id().to_string() {
                    let _ = run("/bin/kill", &["-TERM", pid]);
                }
            }
            if dest.exists() {
                std::thread::sleep(std::time::Duration::from_millis(800));
                if let Err(e) = std::fs::remove_dir_all(&dest) {
                    last = format!("replacing the old copy in {}: {e}", dir.display());
                    let _ = std::fs::remove_dir_all(&tmp);
                    continue;
                }
            }
            if let Err(e) = std::fs::rename(&tmp, &dest) {
                last = format!("moving the copy into place: {e}");
                continue;
            }
            Self::schedule_open(&dest);
            return Ok(());
        }
        Err(last)
    }

    fn relaunch(&self) {
        if let Some(b) = bundle_path() {
            Self::schedule_open(&b);
        }
    }

    fn firewall(&self) -> FwState {
        FwState::Unknown
    }
    fn add_firewall_rule(&self) -> Result<(), String> {
        Err("not on this system".into())
    }
    fn background_enabled(&self) -> Option<bool> {
        None
    }
    fn set_background(&self, _on: bool) -> Result<(), String> {
        Err("not on this system".into())
    }
}

// ---- Windows ----------------------------------------------------------------------------------

/// The program was called farhand before it was otherhand. Take its "start with Windows" entry out,
/// so the old background program does not start again and hold the port the new one needs.
/// Nothing happens on other systems, or when there is no such entry.
#[cfg(windows)]
pub fn forget_old_startup_entry() {
    let _ = run("reg.exe", &["delete", RUN_KEY, "/v", rd_core::names::LEGACY_NAME, "/f"]);
}

#[cfg(not(windows))]
pub fn forget_old_startup_entry() {}

#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

#[cfg(windows)]
impl RealOs {
    fn exe() -> PathBuf {
        std::env::current_exe().unwrap_or_default()
    }

    fn install_folder() -> PathBuf {
        install_dir_override().unwrap_or_else(|| {
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default().join("Programs").join("otherhand")
        })
    }

    fn installed_exe() -> PathBuf {
        Self::install_folder().join("otherhand.exe")
    }

    /// The copy that starts with Windows: the installed one if there is one, else this one.
    fn startup_exe() -> PathBuf {
        let i = Self::installed_exe();
        if i.exists() { i } else { Self::exe() }
    }

    fn same(a: &Path, b: &Path) -> bool {
        a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
    }
}

#[cfg(windows)]
impl Os for RealOs {
    fn perms(&self) -> Option<(bool, bool)> {
        None
    }
    fn requirement(&self) -> Option<String> {
        None
    }
    fn reset(&self, _k: Kind) -> Result<(), String> {
        Ok(())
    }
    fn request(&self, _k: Kind) {}
    fn open_pane(&self, _k: Kind) {}
    fn trigger_local_network(&self) {}
    fn open_local_network_pane(&self) {}

    fn install_state(&self) -> InstallState {
        let me = Self::exe();
        if Self::same(&me, &Self::installed_exe()) {
            InstallState::Installed
        } else {
            InstallState::NotInstalled { running_from: me.parent().map(|p| p.display().to_string()).unwrap_or_default() }
        }
    }

    fn install(&self) -> Result<(), String> {
        let dest = Self::installed_exe();
        let dir = Self::install_folder();
        std::fs::create_dir_all(&dir).map_err(|e| format!("making {}: {e}", dir.display()))?;
        // A copy of otherhand that already runs from there (in the background) is asked to end first.
        let _ = crate::instance::request_stop(&self.home_dir);
        crate::instance::wait_free(&self.home_dir, std::time::Duration::from_secs(6));
        std::fs::copy(Self::exe(), &dest).map_err(|e| format!("copying otherhand into {}: {e}", dir.display()))?;
        // A Start menu entry.
        if let Some(menu) = std::env::var_os("APPDATA").map(PathBuf::from).map(|a| a.join(r"Microsoft\Windows\Start Menu\Programs")) {
            let lnk = menu.join("otherhand.lnk");
            let ps = format!(
                "$s=(New-Object -ComObject WScript.Shell).CreateShortcut('{}'); $s.TargetPath='{}'; $s.WorkingDirectory='{}'; $s.Save()",
                lnk.display().to_string().replace('\'', "''"),
                dest.display().to_string().replace('\'', "''"),
                dir.display().to_string().replace('\'', "''"),
            );
            let _ = run("powershell.exe", &["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &ps]);
        }
        // The firewall rule and the start-with-Windows entry point at the old place: refresh them if they exist.
        if self.background_enabled() == Some(true) {
            let _ = self.set_background(true);
        }
        let mut c = Command::new(&dest);
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0000_0008 | 0x0800_0000); // DETACHED_PROCESS | CREATE_NO_WINDOW
        }
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| format!("starting the installed copy: {e}"))?;
        Ok(())
    }

    fn relaunch(&self) {
        let _ = Command::new(Self::exe()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    }

    fn firewall(&self) -> FwState {
        let (ok, out) = run("netsh.exe", &["advfirewall", "firewall", "show", "rule", "name=otherhand", "verbose"]);
        let exe = Self::startup_exe().to_string_lossy().to_lowercase();
        if ok && out.to_lowercase().contains(&exe) {
            FwState::Open
        } else if out.trim().is_empty() {
            FwState::Unknown
        } else {
            FwState::Missing
        }
    }

    fn add_firewall_rule(&self) -> Result<(), String> {
        let exe = Self::startup_exe();
        let bat = std::env::temp_dir().join("otherhand-firewall.bat");
        let body = format!(
            "@echo off\r\nnetsh advfirewall firewall delete rule name=otherhand >nul 2>&1\r\nnetsh advfirewall firewall add rule name=otherhand dir=in action=allow program=\"{}\" enable=yes profile=any\r\nexit /b %errorlevel%\r\n",
            exe.display()
        );
        std::fs::write(&bat, body).map_err(|e| format!("could not write the firewall helper: {e}"))?;
        // Windows shows its own "make changes to this device?" box; the person answers it.
        let ps = format!("Start-Process -FilePath '{}' -Verb RunAs -WindowStyle Hidden -Wait", bat.display().to_string().replace('\'', "''"));
        let (_, out) = run("powershell.exe", &["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &ps]);
        let _ = std::fs::remove_file(&bat);
        if self.firewall() == FwState::Open {
            Ok(())
        } else if out.to_lowercase().contains("canceled") || out.to_lowercase().contains("cancelled") || out.to_lowercase().contains("operation was canceled") {
            Err("The permission box was closed or answered No, so nothing was changed. Press the button again and choose Yes.".into())
        } else {
            Err("Windows did not add the rule. Press the button again and choose Yes in the box Windows shows. If there is no box, open otherhand as an administrator once (right-click > Run as administrator).".into())
        }
    }

    fn background_enabled(&self) -> Option<bool> {
        let (ok, out) = run("reg.exe", &["query", RUN_KEY, "/v", "otherhand"]);
        Some(ok && out.contains("--background"))
    }

    fn set_background(&self, on: bool) -> Result<(), String> {
        if on {
            let value = format!("\"{}\" --background", Self::startup_exe().display());
            let (ok, out) = run("reg.exe", &["add", RUN_KEY, "/v", "otherhand", "/t", "REG_SZ", "/d", &value, "/f"]);
            if !ok {
                return Err(format!("Windows would not save the start-up entry: {}", out.trim()));
            }
            // Start it now too, so the PC is reachable without a restart (the window hands over to it).
            let mut c = Command::new(Self::startup_exe());
            {
                use std::os::windows::process::CommandExt;
                c.creation_flags(0x0000_0008 | 0x0800_0000);
            }
            let _ = c.arg("--background").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
            Ok(())
        } else {
            let (ok, out) = run("reg.exe", &["delete", RUN_KEY, "/v", "otherhand", "/f"]);
            if ok || out.contains("unable to find") { Ok(()) } else { Err(format!("Windows would not remove the start-up entry: {}", out.trim())) }
        }
    }
}

// ---- Linux (tests and screenshots only) ---------------------------------------------------------

#[cfg(not(any(windows, target_os = "macos")))]
impl Os for RealOs {
    fn perms(&self) -> Option<(bool, bool)> {
        None
    }
    fn requirement(&self) -> Option<String> {
        None
    }
    fn reset(&self, _k: Kind) -> Result<(), String> {
        Ok(())
    }
    fn request(&self, _k: Kind) {}
    fn open_pane(&self, _k: Kind) {}
    fn trigger_local_network(&self) {}
    fn open_local_network_pane(&self) {}
    fn install_state(&self) -> InstallState {
        InstallState::NotApplicable
    }
    fn install(&self) -> Result<(), String> {
        Err("not on this system".into())
    }
    fn relaunch(&self) {}
    fn firewall(&self) -> FwState {
        FwState::Unknown
    }
    fn add_firewall_rule(&self) -> Result<(), String> {
        Err("not on this system".into())
    }
    fn background_enabled(&self) -> Option<bool> {
        None
    }
    fn set_background(&self, _on: bool) -> Result<(), String> {
        Err("not on this system".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundle_id_is_read_from_the_apps_own_plist() {
        let plist = include_str!("../../../packaging/desktop/Info.plist.in");
        assert_eq!(plist_bundle_id(plist).as_deref(), Some("com.eeestudios.otherhand"));
        assert_eq!(plist_bundle_id("<plist></plist>"), None);
    }

    #[test]
    fn the_designated_requirement_is_found_in_codesign_output() {
        let out = "Executable=/Applications/otherhand.app/Contents/MacOS/otherhand\ndesignated => identifier \"com.eeestudios.otherhand\" and certificate root = H\"0680df7ad786ff8c30bccfcd1cb354bd17a07b29\"\n";
        assert_eq!(parse_designated(out).unwrap(), "identifier \"com.eeestudios.otherhand\" and certificate root = H\"0680df7ad786ff8c30bccfcd1cb354bd17a07b29\"");
        assert_eq!(parse_designated("nothing"), None);
    }
}
