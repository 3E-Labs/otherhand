//! otherhand: the window app. Double-click to open it; no terminal needed.
//!
//! - no arguments: the main window (your network, who is online, adding devices); on Mac and
//!   Windows it also accepts sessions from the other devices while it is open.
//! - `--view NAME`: the live window for one device (the main window starts it
//!   when you press Connect).
//! - `--background`: Windows only, started by the window when it closes (if you switched that on) or
//!   by Windows at sign-in: no window, keeps this PC reachable; opening the window hands over.
//! - `--screenshot FILE [screen]`: draw a screen to a PNG with made-up content
//!   (for checking the look without a display).
#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod banner;
mod engine;
mod gfx;
mod instance;
mod keymap;
mod plain;
mod raster;
mod ready;
mod shell;
mod sysos;
mod theme;
mod viewer;

use shell::{FrameBuf, Handler, Shell, WindowSpec};

fn fatal(msg: &str) {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        use windows::core::PCWSTR;
        let t: Vec<u16> = "otherhand".encode_utf16().chain([0]).collect();
        let m: Vec<u16> = msg.encode_utf16().chain([0]).collect();
        unsafe { MessageBoxW(None, PCWSTR(m.as_ptr()), PCWSTR(t.as_ptr()), MB_OK | MB_ICONERROR) };
    }
    #[cfg(target_os = "macos")]
    {
        let esc = msg.replace('\\', "\\\\").replace('"', "\\\"");
        let _ = std::process::Command::new("osascript")
            .args(["-e", &format!("display dialog \"{esc}\" with title \"otherhand\" buttons {{\"OK\"}} default button \"OK\" with icon stop")])
            .status();
    }
    eprintln!("otherhand: {msg}");
}

/// Log to a file in the app folder (there is no terminal to read).
fn init_logging(home: &rd_core::store::Home) -> Option<String> {
    let path = home.dir.join("app.log");
    std::fs::create_dir_all(&home.dir).ok()?;
    // Start a new file when the old one is large.
    if std::fs::metadata(&path).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        let _ = std::fs::rename(&path, home.dir.join("app.old.log"));
    }
    let f = std::fs::OpenOptions::new().create(true).append(true).open(&path).ok()?;
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn,rd_net=info,rd_gui=info".into());
    tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_writer(std::sync::Mutex::new(f)).init();
    Some(path.display().to_string())
}

struct NullShell;
impl Shell for NullShell {
    fn set_title(&mut self, _t: &str) {}
    fn clipboard_get(&mut self) -> Option<String> {
        None
    }
    fn clipboard_set(&mut self, _t: &str) {}
    fn redraw(&mut self) {}
    fn quit(&mut self) {}
}

/// Draw a handler a few times at a size and save the result.
fn screenshot(mut h: Box<dyn Handler>, out: &str, w: u32, h_px: u32, scale: f32) -> anyhow::Result<()> {
    let mut sh = NullShell;
    h.event(shell::Ev::Resize { w, h: h_px, scale }, &mut sh);
    // Each tick runs a layout pass only when something asks for one: make every pass count, so the
    // picture is laid out as the real window would be after a few frames.
    // Time passes between the passes too, so a popup that fades in is fully there in the picture.
    for _ in 0..8 {
        h.event(shell::Ev::Focus(true), &mut sh);
        h.tick(&mut sh);
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    let mut fb = FrameBuf::new(w, h_px);
    h.paint(&mut fb);
    raster::write_png(std::path::Path::new(out), &fb)?;
    println!("wrote {out}");
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = real_main(&args);
    if let Err(e) = r {
        tracing::error!("{e:#}");
        fatal(&format!("{e:#}"));
        std::process::exit(1);
    }
    // Background tasks may still hold the network; leave now.
    std::process::exit(0);
}

fn real_main(args: &[String]) -> anyhow::Result<()> {
    match args.first().map(String::as_str) {
        Some("--screenshot") => {
            let out = args.get(1).cloned().unwrap_or_else(|| "otherhand.png".into());
            let which = args.get(2).map(String::as_str).unwrap_or("devices");
            // `NAME@min` draws the screen at the smallest window size the app allows (560 by 480).
            let (which, min) = match which.strip_suffix("@min") {
                Some(name) => (name, true),
                None => (which, false),
            };
            let scale: f32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(1.0);
            let (w, h) = if min { ((560.0 * scale) as u32, (480.0 * scale) as u32) } else { ((760.0 * scale) as u32, (720.0 * scale) as u32) };
            let (h1, w1, h_px) = match which {
                "viewer" => (viewer::ViewerApp::demo(), 1280.0 * scale, 800.0 * scale),
                "viewer-menu" => (viewer::ViewerApp::demo_menu(), 1280.0 * scale, 800.0 * scale),
                "viewer-connecting" => (viewer::ViewerApp::demo_connecting(), 1280.0 * scale, 800.0 * scale),
                "banner" => (Box::new(banner::BannerApp::demo("otherhand session: Laptop (view, input, clipboard)".into())) as Box<dyn Handler>, banner::WIDTH * scale, banner::HEIGHT * scale),
                "banner-stopping" => (Box::new(banner::BannerApp::demo_stopping("otherhand session: Laptop (view, input, clipboard)".into())) as Box<dyn Handler>, banner::WIDTH * scale, banner::HEIGHT * scale),
                "viewer-ended" => (viewer::ViewerApp::demo_ended(), 1280.0 * scale, 800.0 * scale),
                other => (app::demo_screen(other), w as f32, h as f32),
            };
            screenshot(h1, &out, w1 as u32, h_px as u32, scale)
        }
        Some("--view") => {
            let name = args.get(1).cloned().ok_or_else(|| anyhow::anyhow!("--view needs a device name"))?;
            let home = engine::app_home()?;
            let _ = init_logging(&home);
            let app = viewer::ViewerApp::new(home, name.clone())?;
            shell::run(
                WindowSpec { title: format!("otherhand - {name}"), width: 1280.0, height: 800.0, min_width: 640.0, min_height: 400.0, banner: false },
                Box::new(app),
            )
        }
        Some("--banner") => {
            let text = args.get(1).cloned().unwrap_or_else(|| "otherhand: another of your devices is controlling this Mac".into());
            shell::run(
                WindowSpec { title: "otherhand banner".into(), width: banner::WIDTH, height: banner::HEIGHT, min_width: banner::WIDTH, min_height: banner::HEIGHT, banner: true },
                Box::new(banner::BannerApp::new(text)),
            )
        }
        Some("--mac-check") => {
            let out = args.get(1).cloned();
            mac_check(out.as_deref())
        }
        Some("--background") => background(),
        None => {
            let home = engine::app_home()?;
            // Only one otherhand per computer. A background one is asked to hand over.
            let _inst = match instance::acquire(&home.dir, instance::Role::Window, std::time::Duration::from_secs(6)) {
                Ok(i) => i,
                Err(_) => {
                    fatal("otherhand is already open on this computer. Look for its window (on Windows, in the taskbar), or close it and open otherhand again.");
                    return Ok(());
                }
            };
            // An earlier version paired devices one by one; its folder is moved aside, never deleted.
            let old = engine::retire_old_setup(&home)?;
            let log = init_logging(&home);
            if let Some(o) = &old {
                tracing::info!("moved an older setup aside: {}", o.display());
            }
            #[cfg(target_os = "macos")]
            if let Ok(exe) = std::env::current_exe() {
                // The session banner is this program again, started with --banner.
                rd_platform::mac::set_banner_command(vec![exe.to_string_lossy().into_owned(), "--banner".into()]);
            }
            tracing::info!("otherhand {} starting, home {}", env!("CARGO_PKG_VERSION"), home.dir.display());
            let app = app::MainApp::new(home, log, old)?;
            shell::run(WindowSpec { title: "otherhand".into(), width: 760.0, height: 720.0, min_width: 560.0, min_height: 480.0, banner: false }, Box::new(app))
        }
        Some(other) => anyhow::bail!("unknown option {other}. Open otherhand with no options for the window."),
    }
}

/// No window: join the network and accept sessions until a window asks this program to leave.
fn background() -> anyhow::Result<()> {
    let home = engine::app_home()?;
    let inst = match instance::acquire(&home.dir, instance::Role::Background, std::time::Duration::from_secs(8)) {
        Ok(i) => i,
        Err(_) => return Ok(()), // something already runs: nothing to do
    };
    let _ = init_logging(&home);
    if !home.is_initialised() || home.roster().ok().flatten().is_none() {
        return Ok(());
    }
    let engine = engine::Engine::new(&home)?;
    engine.start_node();
    tracing::info!("otherhand {} background, home {}", env!("CARGO_PKG_VERSION"), home.dir.display());
    while !inst.stop_requested() {
        // Nobody reads the screen here: drop what the engine reports.
        while engine.rx.try_recv().is_ok() {}
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    tracing::info!("otherhand background: a window took over");
    Ok(())
}

/// Test aid (Mac): report what macOS lets otherhand do and whether a picture of the screen comes
/// out, without opening a window and without touching the pointer or keyboard.
#[cfg(target_os = "macos")]
fn mac_check(out: Option<&str>) -> anyhow::Result<()> {
    use std::fmt::Write;
    let mut r = String::new();
    let p = rd_platform::mac::permissions();
    let _ = writeln!(r, "otherhand {} mac-check", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(r, "bundle: {}", sysos::bundle_path().map(|p| p.display().to_string()).unwrap_or_else(|| "(not in an app folder)".into()));
    let _ = writeln!(r, "screen_recording: {}", p.screen_recording);
    let _ = writeln!(r, "accessibility: {}", p.accessibility);
    match rd_platform::open(rd_platform::Kind::Auto) {
        Err(e) => {
            let _ = writeln!(r, "platform: refused: {e:#}");
        }
        Ok(mut pl) => {
            let _ = writeln!(r, "platform: {}", pl.description);
            match pl.screen.monitors() {
                Err(e) => {
                    let _ = writeln!(r, "monitors: error {e:#}");
                }
                Ok(ms) => {
                    for m in &ms {
                        let _ = writeln!(r, "monitor {}: {} at ({}, {}) {}x{} primary={}", m.index, m.name, m.x, m.y, m.width, m.height, m.primary);
                    }
                    if let Some(m) = ms.first() {
                        let t = std::time::Instant::now();
                        match pl.screen.capture(m) {
                            Err(e) => {
                                let _ = writeln!(r, "capture: error {e:#}");
                            }
                            Ok(img) => {
                                let n = (img.width * img.height) as usize;
                                let mut distinct = std::collections::HashSet::new();
                                for i in (0..n).step_by(97) {
                                    distinct.insert([img.bgra[i * 4], img.bgra[i * 4 + 1], img.bgra[i * 4 + 2]]);
                                }
                                let _ = writeln!(r, "capture: {}x{} in {:?}, {} distinct colours in a sample", img.width, img.height, t.elapsed(), distinct.len());
                                if let Some(path) = out {
                                    let png = format!("{path}.png");
                                    let mut px = Vec::with_capacity(n);
                                    for c in img.bgra.chunks_exact(4) {
                                        px.push(crate::shell::pack(c[2], c[1], c[0]));
                                    }
                                    let fb = crate::shell::FrameBuf { w: img.width, h: img.height, px };
                                    let _ = crate::raster::write_png(std::path::Path::new(&png), &fb);
                                    let _ = writeln!(r, "picture: {png}");
                                }
                            }
                        }
                    }
                }
            }
            let _ = writeln!(r, "clipboard: {}", if pl.clipboard.get_text().is_ok() { "readable" } else { "error" });
        }
    }
    match rd_platform::pointer_position() {
        Ok((x, y)) => {
            let _ = writeln!(r, "pointer: ({x}, {y})");
        }
        Err(e) => {
            let _ = writeln!(r, "pointer: error {e:#}");
        }
    }
    match out {
        Some(path) => std::fs::write(path, r)?,
        None => print!("{r}"),
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn mac_check(_out: Option<&str>) -> anyhow::Result<()> {
    anyhow::bail!("--mac-check only exists on the Mac")
}
