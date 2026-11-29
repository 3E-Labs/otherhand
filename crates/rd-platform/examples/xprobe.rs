//! Test helper for the X11 end-to-end script (scripts/e2e-linux.sh). Not shipped.
//!
//!   xprobe pos                    print the pointer position
//!   xprobe pixel X Y              print the screen's colour there as "R G B"
//!   xprobe move X Y               move the pointer (XTEST)
//!   xprobe click                  left click (XTEST)
//!   xprobe key NAME               press and release a key (XTEST)
//!   xprobe pattern SECONDS        show a known picture full screen and print the
//!                                 keys and buttons it receives
//!   xprobe clip-get               print the clipboard text
//!   xprobe clip-hold TEXT SECS    own the clipboard with TEXT for SECS seconds

#[cfg(all(unix, not(target_os = "macos")))]
fn main() -> anyhow::Result<()> {
    use rd_platform::x11::{Viewer, ViewerEvent};
    use std::io::Write;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut p = rd_platform::open(rd_platform::Kind::X11)?;
    match a.as_slice() {
        ["pos"] => {
            let (x, y) = rd_platform::x11::pointer_position()?;
            println!("{x} {y}");
        }
        ["pixel", x, y] => {
            let m = p.screen.monitors()?.remove(0);
            let img = p.screen.capture(&m)?;
            let (x, y): (u32, u32) = (x.parse()?, y.parse()?);
            let i = ((y * img.width + x) * 4) as usize;
            println!("{} {} {}", img.bgra[i + 2], img.bgra[i + 1], img.bgra[i]);
        }
        ["move", x, y] => p.input.pointer_move(x.parse()?, y.parse()?)?,
        ["click"] => {
            p.input.button(rd_core::proto::Button::Left, true)?;
            p.input.button(rd_core::proto::Button::Left, false)?;
        }
        ["key", name] => {
            let k = rd_platform::keys::named(name).ok_or_else(|| anyhow::anyhow!("unknown key"))?;
            p.input.key(k, true)?;
            p.input.key(k, false)?;
        }
        ["pattern", secs] => {
            let m = p.screen.monitors()?.remove(0);
            let (w, h) = (m.width, m.height);
            let mut bgra = vec![0u8; (w * h * 4) as usize];
            for y in 0..h {
                for x in 0..w {
                    let i = ((y * w + x) * 4) as usize;
                    let (r, g, b) = match (x < w / 2, y < h / 2) {
                        (true, true) => (255, 0, 0),
                        (false, true) => (0, 255, 0),
                        (true, false) => (0, 0, 255),
                        (false, false) => (255, 255, 255),
                    };
                    bgra[i..i + 4].copy_from_slice(&[b, g, r, 255]);
                }
            }
            let mut v = Viewer::open("pattern", w, h)?;
            let end = std::time::Instant::now() + std::time::Duration::from_secs(secs.parse()?);
            let mut out = std::io::stdout();
            let mut drawn = false;
            while std::time::Instant::now() < end {
                if !drawn {
                    v.present(w, h, &bgra)?;
                    drawn = true;
                    println!("ready");
                }
                for ev in v.poll()? {
                    match ev {
                        ViewerEvent::Key(k, true) => println!("key {k:#x}"),
                        ViewerEvent::Button(b, true) => println!("button {b:?}"),
                        ViewerEvent::Scroll(dx, dy) => println!("scroll {dx} {dy}"),
                        _ => {}
                    }
                }
                out.flush()?;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        ["clip-get"] => println!("{}", p.clipboard.get_text()?),
        ["clip-hold", text, secs] => {
            p.clipboard.set_text(text)?;
            println!("holding");
            std::io::stdout().flush()?;
            std::thread::sleep(std::time::Duration::from_secs(secs.parse()?));
        }
        _ => anyhow::bail!("see the comment at the top of xprobe.rs"),
    }
    Ok(())
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn main() {}
