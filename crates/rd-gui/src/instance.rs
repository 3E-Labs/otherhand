//! One otherhand per computer. The window and the background program (Windows) share one lock in the
//! app folder. A window that finds a background program holding it asks it to hand over (a file the
//! background program watches); two windows cannot run at once, and the second says so in words.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Window,
    Background,
}

impl Role {
    fn word(self) -> &'static str {
        match self {
            Role::Window => "window",
            Role::Background => "background",
        }
    }
}

pub struct Instance {
    _lock: File,
    dir: PathBuf,
}

#[derive(Debug)]
pub struct Held {
    pub role: Role,
}

fn lock_path(dir: &Path) -> PathBuf {
    dir.join("app.lock")
}

fn who_path(dir: &Path) -> PathBuf {
    dir.join("app.holder")
}

fn stop_path(dir: &Path) -> PathBuf {
    dir.join("stop.request")
}

fn holder_role(dir: &Path) -> Role {
    match std::fs::read_to_string(who_path(dir)) {
        Ok(t) if t.contains("background") => Role::Background,
        _ => Role::Window,
    }
}

fn try_take(dir: &Path) -> Option<File> {
    let f = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(lock_path(dir)).ok()?;
    f.try_lock().ok()?;
    Some(f)
}

/// Take the lock, waiting up to `wait` for the one who has it to leave. A background program that
/// holds it is asked to leave at once.
pub fn acquire(dir: &Path, role: Role, wait: Duration) -> Result<Instance, Held> {
    let _ = std::fs::create_dir_all(dir);
    let start = Instant::now();
    loop {
        if let Some(f) = try_take(dir) {
            let _ = std::fs::write(who_path(dir), format!("{} {}\n", std::process::id(), role.word()));
            let _ = std::fs::remove_file(stop_path(dir));
            return Ok(Instance { _lock: f, dir: dir.to_path_buf() });
        }
        let holder = holder_role(dir);
        if role == Role::Window && holder == Role::Background {
            let _ = request_stop(dir);
        }
        if start.elapsed() >= wait {
            return Err(Held { role: holder });
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// Ask a background otherhand to end.
pub fn request_stop(dir: &Path) -> std::io::Result<()> {
    std::fs::write(stop_path(dir), b"stop\n")
}

/// Wait until nobody holds the lock (or the time is up). Returns whether it is free.
#[allow(dead_code)]
pub fn wait_free(dir: &Path, wait: Duration) -> bool {
    let start = Instant::now();
    loop {
        if try_take(dir).is_some() {
            return true;
        }
        if start.elapsed() >= wait {
            return false;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

impl Instance {
    /// A window asked this (background) program to end.
    pub fn stop_requested(&self) -> bool {
        stop_path(&self.dir).exists()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_window_is_refused_after_waiting_and_names_who_holds_it() {
        let d = tempfile::tempdir().unwrap();
        let first = acquire(d.path(), Role::Window, Duration::ZERO).unwrap();
        let second = acquire(d.path(), Role::Window, Duration::from_millis(300));
        assert!(matches!(second, Err(Held { role: Role::Window })));
        drop(first);
        assert!(acquire(d.path(), Role::Window, Duration::ZERO).is_ok(), "free again once the first ends");
    }

    #[test]
    fn a_window_asks_the_background_program_to_hand_over() {
        let d = tempfile::tempdir().unwrap();
        let bg = acquire(d.path(), Role::Background, Duration::ZERO).unwrap();
        let path = d.path().to_path_buf();
        let t = std::thread::spawn(move || acquire(&path, Role::Window, Duration::from_secs(5)).is_ok());
        for _ in 0..100 {
            if bg.stop_requested() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(bg.stop_requested(), "the background program is asked to stop");
        drop(bg);
        assert!(t.join().unwrap(), "the window takes over");
        assert!(!stop_path(d.path()).exists(), "the request is cleared for next time");
    }

    #[test]
    fn two_background_programs_do_not_stack() {
        let d = tempfile::tempdir().unwrap();
        let _a = acquire(d.path(), Role::Background, Duration::ZERO).unwrap();
        assert!(acquire(d.path(), Role::Background, Duration::from_millis(200)).is_err());
    }
}
