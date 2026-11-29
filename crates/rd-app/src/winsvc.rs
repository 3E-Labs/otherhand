//! The Windows service.
//!
//! The service runs as SYSTEM and does no screen work itself. It keeps one
//! helper process running in the session at the physical console: the same
//! program, started as SYSTEM inside that session with `host --session-helper`.
//! Running as SYSTEM in the user's session is what lets the helper follow the
//! input desktop to the lock screen and UAC prompts. When someone logs off, logs
//! in or switches user, the console session changes and the helper is restarted
//! there.
//!
//! Install copies the program to `%ProgramFiles%\otherhand`, where only
//! administrators can change it, because that file runs as SYSTEM.

use anyhow::{Context, Result, bail};
use rd_core::names::APP_NAME;
use rd_platform::winmap::command_line;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Security::{
    DuplicateTokenEx, SecurityImpersonation, SetTokenInformation, TOKEN_ALL_ACCESS, TokenPrimary, TokenSessionId,
};
use windows::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId;
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW, GetCurrentProcess, OpenProcessToken,
    PROCESS_INFORMATION, STARTUPINFOW, TerminateProcess, WaitForSingleObject,
};
use windows::core::PWSTR;
use windows_service::service::{
    ServiceAccess, ServiceControl, ServiceControlAccept, ServiceErrorControl, ServiceExitCode, ServiceInfo,
    ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};

pub const SERVICE_NAME: &str = APP_NAME;

/// `%ProgramData%\otherhand`: the host's config when it runs as the service.
pub fn system_home() -> PathBuf {
    let base = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    base.join(APP_NAME)
}

fn install_dir() -> PathBuf {
    let base = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
    base.join(APP_NAME)
}

/// Only SYSTEM and Administrators may read the system config folder: it holds
/// the device key. SIDs are used so this works in every Windows language.
pub fn lock_down(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let out = std::process::Command::new("icacls")
        .arg(dir)
        .args(["/inheritance:r", "/grant:r", "*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F", "/Q"])
        .output()
        .context("running icacls")?;
    if !out.status.success() {
        bail!("icacls could not set the folder's permissions: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

fn log(line: &str) {
    use std::io::Write;
    let path = system_home().join("service.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{} {line}", rd_core::now_ms());
    }
}

fn manager(access: ServiceManagerAccess) -> Result<ServiceManager> {
    ServiceManager::local_computer(None::<&str>, access)
        .context("cannot reach the Windows service manager; run this from a terminal opened as administrator")
}

pub fn install() -> Result<()> {
    let home = rd_core::store::Home { dir: system_home() };
    if !home.is_initialised() {
        bail!(
            "set up the system config first, from this administrator terminal:\n  {APP_NAME} --system init --name <this computer> --roles host\n  {APP_NAME} --system join <code from a device already in your network>"
        );
    }
    lock_down(&home.dir)?;
    let dir = install_dir();
    std::fs::create_dir_all(&dir)?;
    let exe = dir.join(format!("{APP_NAME}.exe"));
    let me = std::env::current_exe()?;
    if me != exe {
        std::fs::copy(&me, &exe).with_context(|| format!("copying the program to {}", exe.display()))?;
    }
    let m = manager(ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)?;
    let info = ServiceInfo {
        name: OsString::from(SERVICE_NAME),
        display_name: OsString::from(format!("{APP_NAME} host")),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: exe.clone(),
        launch_arguments: vec!["--system".into(), "service".into(), "run".into()],
        dependencies: vec![],
        account_name: None, // LocalSystem
        account_password: None,
    };
    let svc = m
        .create_service(&info, ServiceAccess::CHANGE_CONFIG | ServiceAccess::START)
        .context("creating the service (is it installed already? run `service uninstall` first)")?;
    svc.set_description("Lets the devices in your roster reach this computer. Shows a banner during sessions.")?;
    let port = home.policy()?.port;
    // One inbound UDP rule for the program, so Windows does not ask.
    let _ = std::process::Command::new("netsh")
        .args(["advfirewall", "firewall", "delete", "rule", &format!("name={APP_NAME}")])
        .output();
    let rule = std::process::Command::new("netsh")
        .args(["advfirewall", "firewall", "add", "rule", &format!("name={APP_NAME}"), "dir=in", "action=allow", "protocol=UDP"])
        .arg(format!("localport={port}"))
        .arg(format!("program={}", exe.display()))
        .output();
    let rule_ok = rule.as_ref().is_ok_and(|o| o.status.success());
    svc.start::<&str>(&[]).context("starting the service")?;
    println!("Installed and started the {APP_NAME} service.");
    println!("Program: {}", exe.display());
    println!("Config:  {} (SYSTEM and Administrators only)", home.dir.display());
    println!("Log:     {}", home.dir.join("host.log").display());
    if !rule_ok {
        println!("Note: could not add the firewall rule; Windows may ask to allow {APP_NAME} on the first session.");
    }
    Ok(())
}

pub fn uninstall() -> Result<()> {
    let m = manager(ServiceManagerAccess::CONNECT)?;
    let svc = m
        .open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE)
        .context("the service is not installed")?;
    if svc.query_status()?.current_state != ServiceState::Stopped {
        let _ = svc.stop();
        let end = Instant::now() + Duration::from_secs(15);
        while Instant::now() < end && svc.query_status()?.current_state != ServiceState::Stopped {
            std::thread::sleep(Duration::from_millis(300));
        }
    }
    svc.delete()?;
    let _ = std::process::Command::new("netsh")
        .args(["advfirewall", "firewall", "delete", "rule", &format!("name={APP_NAME}")])
        .output();
    println!("Removed the {APP_NAME} service and its firewall rule.");
    println!("Kept: {} (config and audit log) and {}. Delete them by hand if you want them gone.", system_home().display(), install_dir().display());
    Ok(())
}

pub fn control(action: &str) -> Result<()> {
    let m = manager(ServiceManagerAccess::CONNECT)?;
    let svc = m
        .open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS | ServiceAccess::START | ServiceAccess::STOP)
        .context("the service is not installed")?;
    match action {
        "start" => svc.start::<&str>(&[])?,
        "stop" => {
            svc.stop()?;
        }
        _ => {}
    }
    std::thread::sleep(Duration::from_millis(500));
    println!("{APP_NAME} service: {:?}", svc.query_status()?.current_state);
    Ok(())
}

// ---------------------------------------------------------------------------
// Running as the service

define_windows_service!(ffi_service_main, service_main);

/// Called when Windows starts the program as the service.
pub fn run_dispatcher() -> Result<()> {
    service_dispatcher::start(SERVICE_NAME, ffi_service_main).context("this command is only for the service manager")?;
    Ok(())
}

fn service_main(_args: Vec<OsString>) {
    if let Err(e) = run_service() {
        log(&format!("service stopped with an error: {e:#}"));
    }
}

fn run_service() -> Result<()> {
    let (stop_tx, stop_rx) = mpsc::channel();
    let handler = move |ev| match ev {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            let _ = stop_tx.send(());
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    let status = service_control_handler::register(SERVICE_NAME, handler)?;
    let set = |state: ServiceState| {
        status.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: state,
            controls_accepted: if state == ServiceState::Running {
                ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
            } else {
                ServiceControlAccept::empty()
            },
            exit_code: ServiceExitCode::Win32(0),
            checkpoint: 0,
            wait_hint: Duration::from_secs(5),
            process_id: None,
        })
    };
    set(ServiceState::Running)?;
    log("service started");

    let mut helper: Option<Helper> = None;
    let mut backoff = Duration::from_secs(2);
    let mut next_try = Instant::now();
    loop {
        if stop_rx.recv_timeout(Duration::from_secs(1)).is_ok() {
            break;
        }
        let session = unsafe { WTSGetActiveConsoleSessionId() };
        if session == 0xFFFF_FFFF {
            // Between sessions (switching user): wait.
            continue;
        }
        if let Some(h) = &helper {
            if h.session != session {
                log(&format!("console moved to session {session}; restarting the helper"));
                helper.take().unwrap().kill();
            } else if h.exited() {
                log("helper ended; restarting it");
                helper = None;
                next_try = Instant::now() + backoff;
                backoff = (backoff * 2).min(Duration::from_secs(60));
            }
        }
        if helper.is_none() && Instant::now() >= next_try {
            match Helper::spawn(session) {
                Ok(h) => {
                    log(&format!("helper started in session {session}"));
                    helper = Some(h);
                    if backoff > Duration::from_secs(2) {
                        // Reset once a helper has stayed up for a while.
                        next_try = Instant::now();
                    }
                }
                Err(e) => {
                    log(&format!("could not start the helper: {e:#}"));
                    next_try = Instant::now() + backoff;
                    backoff = (backoff * 2).min(Duration::from_secs(60));
                }
            }
        }
        if let Some(h) = &helper
            && h.started.elapsed() > Duration::from_secs(120)
        {
            backoff = Duration::from_secs(2);
        }
    }
    if let Some(h) = helper.take() {
        h.kill();
    }
    log("service stopped");
    set(ServiceState::Stopped)?;
    Ok(())
}

struct Helper {
    process: HANDLE,
    session: u32,
    started: Instant,
}

impl Helper {
    /// Start `host --session-helper` as SYSTEM inside `session`.
    fn spawn(session: u32) -> Result<Helper> {
        let exe = std::env::current_exe()?;
        let home = system_home();
        let log_file = home.join("host.log");
        let cmd = command_line(&[
            &exe.to_string_lossy(),
            "--system",
            "--log-file",
            &log_file.to_string_lossy(),
            "node",
            "--platform",
            "windows",
            "--session-helper",
        ]);
        let mut cmd_w: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
        let mut desktop: Vec<u16> = "winsta0\\default".encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let mut mine = HANDLE::default();
            OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut mine).context("OpenProcessToken")?;
            let mut token = HANDLE::default();
            let r = DuplicateTokenEx(mine, TOKEN_ALL_ACCESS, None, SecurityImpersonation, TokenPrimary, &mut token);
            let _ = CloseHandle(mine);
            r.context("DuplicateTokenEx")?;
            let result = (|| -> Result<Helper> {
                SetTokenInformation(token, TokenSessionId, &session as *const u32 as *const _, 4)
                    .context("SetTokenInformation (the service must run as SYSTEM)")?;
                let si = STARTUPINFOW {
                    cb: std::mem::size_of::<STARTUPINFOW>() as u32,
                    lpDesktop: PWSTR(desktop.as_mut_ptr()),
                    ..Default::default()
                };
                let mut pi = PROCESS_INFORMATION::default();
                CreateProcessAsUserW(
                    Some(token),
                    None,
                    Some(PWSTR(cmd_w.as_mut_ptr())),
                    None,
                    None,
                    false,
                    CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
                    None,
                    None,
                    &si,
                    &mut pi,
                )
                .context("CreateProcessAsUserW")?;
                let _ = CloseHandle(pi.hThread);
                Ok(Helper { process: pi.hProcess, session, started: Instant::now() })
            })();
            let _ = CloseHandle(token);
            result
        }
    }

    fn exited(&self) -> bool {
        unsafe { WaitForSingleObject(self.process, 0) == WAIT_OBJECT_0 }
    }

    fn kill(self) {
        unsafe {
            let _ = TerminateProcess(self.process, 0);
            let _ = WaitForSingleObject(self.process, 5000);
            let _ = CloseHandle(self.process);
        }
    }
}
