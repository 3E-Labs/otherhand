//! The Windows clipboard: text only.
//!
//! This calls the Win32 clipboard through `clipboard-win` directly (the crate
//! `arboard` is a thin layer over), because `arboard` hid what we need to know:
//!
//! * its `get_text` reports every failed read, including "the owner could not hand
//!   the text over", as `ContentNotAvailable`, which the old code turned into `""`;
//! * its `set_text` ignores a failed `EmptyClipboard`;
//! * it gives up on a busy clipboard after 5 tries 5 ms apart (25 ms), and
//!   Windows 11's clipboard history, clipboard managers and the remote-session
//!   clipboard helper can keep it open for longer after each change.
//!
//! The read goes through `read_unicode_text` (Win32 calls, one error per call) and each
//! look is made by `clip_read::look_with_reopen`: a Windows test run showed every
//! read right after a write failing its first look with error 1418 ("Thread does not have
//! a clipboard open") although `OpenClipboard` had just succeeded.
//!
//! How a read decides between text, "nothing there" and an error is in
//! `clip_read` (tested on every platform). Nothing is kept alive between calls:
//! Windows owns the text from `SetClipboardData` on, and holding the clipboard
//! open longer than one operation would freeze other programs' copy and paste.

use crate::Clipboard;
use crate::clip_read::{self, Attempt, Look, Source};
use anyhow::{Result, anyhow, bail};
use clipboard_win::{Clipboard as Open, EnumFormats, formats, options, raw};
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, GetLastError, HGLOBAL, HWND, SetLastError, WIN32_ERROR};
use windows::Win32::System::DataExchange::{GetClipboardData, GetClipboardOwner, GetOpenClipboardWindow};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
use windows::core::PWSTR;

/// `CF_UNICODETEXT`.
const CF_UNICODETEXT_ID: u32 = formats::CF_UNICODETEXT;

pub struct WinClipboard;

impl WinClipboard {
    /// [`Clipboard::get_text`], and one line per look at the clipboard (what it
    /// showed and its sequence number), for the live test and its report.
    pub fn get_text_traced(&mut self) -> (Result<String>, Vec<String>) {
        let mut trace = Vec::new();
        let text = clip_read::read_text_traced(&mut Win32::default(), &mut trace).map_err(|e| anyhow!("{e}; {}", describe()));
        (text, trace)
    }
}

impl Clipboard for WinClipboard {
    fn get_text(&mut self) -> Result<String> {
        self.get_text_traced().0
    }

    fn set_text(&mut self, text: &str) -> Result<()> {
        let mut trouble = String::new();
        for n in 0..clip_read::MAX_LOOKS {
            match Open::new() {
                Ok(_open) => {
                    // Not `let _ =`: a clipboard that cannot be emptied is an error here.
                    raw::empty().map_err(|e| anyhow!("EmptyClipboard failed: {e}"))?;
                    return raw::set_string_with(text, options::NoClear)
                        .map_err(|e| anyhow!("SetClipboardData(CF_UNICODETEXT) failed: {e}"));
                }
                Err(e) => trouble = format!("OpenClipboard failed: {e}"),
            }
            if n + 1 < clip_read::MAX_LOOKS {
                std::thread::sleep(Duration::from_millis(clip_read::STEP_MS));
            }
        }
        bail!("could not open the clipboard to write it, tried for about a second: {trouble}; {}", describe())
    }
}

/// One look at the real clipboard.
#[derive(Default)]
struct Win32 {
    /// What the last look had to do beyond a plain open-and-read (see `clip_read::look_with_reopen`).
    note: Option<String>,
}

impl Source for Win32 {
    fn look(&mut self) -> (Look, u32) {
        let (got, note) = clip_read::look_with_reopen(open_and_read, |ms| std::thread::sleep(Duration::from_millis(ms)));
        self.note = note;
        got
    }

    fn note(&mut self) -> Option<String> {
        self.note.take()
    }

    fn pause(&mut self, ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

/// Open the clipboard, read the text while holding it, close it.
fn open_and_read() -> Attempt {
    let _open = match Open::new() {
        Ok(open) => open,
        Err(e) => return Attempt::Done(Look::Busy(format!("OpenClipboard failed: {e}")), sequence()),
    };
    // Read while we hold the clipboard: nobody can change it under us.
    let seq = sequence();
    if !clipboard_win::is_format_avail(formats::CF_UNICODETEXT) {
        return Attempt::Done(Look::NoText, seq);
    }
    match unsafe { read_unicode_text() } {
        Ok(text) => Attempt::Done(Look::Text(text), seq),
        Err(fail) if fail.code == clip_read::NOT_OPEN => Attempt::NotOpen(fail.to_string(), seq),
        Err(fail) => Attempt::Done(Look::Unreadable(fail.to_string()), seq),
    }
}

/// Which Win32 call failed while reading, and the error it left (0 = it set none).
struct ReadFail {
    call: &'static str,
    code: u32,
}

impl std::fmt::Display for ReadFail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.code == 0 {
            write!(f, "{}(CF_UNICODETEXT) failed and left no error code", self.call)
        } else {
            write!(f, "{}(CF_UNICODETEXT) failed: {}", self.call, std::io::Error::from_raw_os_error(self.code as i32))
        }
    }
}

/// The text on the clipboard, which the caller has open. `clipboard-win`'s `get_string` did
/// this, but it reports whatever `GetLastError` holds when any of its steps fails, so the
/// the "error 1418" seen on a Windows test run could not be told from a stale error. Here the error is cleared
/// first and read right after the one call that failed, and the call is named.
unsafe fn read_unicode_text() -> Result<String, ReadFail> {
    let fail = |call| ReadFail { call, code: unsafe { GetLastError() }.0 };
    unsafe { SetLastError(WIN32_ERROR(0)) };
    let handle = unsafe { GetClipboardData(CF_UNICODETEXT_ID) }.map_err(|_| fail("GetClipboardData"))?;
    // The clipboard keeps the memory: lock it, copy the text out, unlock it.
    let mem = HGLOBAL(handle.0);
    let bytes = unsafe { GlobalSize(mem) };
    if bytes == 0 {
        return Err(fail("GlobalSize"));
    }
    let ptr = unsafe { GlobalLock(mem) } as *const u16;
    if ptr.is_null() {
        return Err(fail("GlobalLock"));
    }
    let units = unsafe { std::slice::from_raw_parts(ptr, bytes / 2) };
    // Windows ends the text with a NUL; the block can be longer than the text.
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    let text = String::from_utf16_lossy(&units[..end]);
    let _ = unsafe { GlobalUnlock(mem) };
    Ok(text)
}

/// The clipboard sequence number: Windows adds one on every change. 0 = unknown.
fn sequence() -> u32 {
    clipboard_win::seq_num().map_or(0, |n| n.get())
}

/// A line saying what is on the clipboard and who has it, for error messages and
/// the live test: the sequence number, the formats, the program that owns the
/// clipboard content, and the program that has it open right now. Never the text.
pub(crate) fn describe() -> String {
    let seq = sequence();
    let owner = program_of(unsafe { GetClipboardOwner() });
    let open_in = program_of(unsafe { GetOpenClipboardWindow() });
    let formats = match Open::new() {
        Ok(_open) => EnumFormats::new()
            .map(|f| raw::format_name_big(f).unwrap_or_else(|| format!("#{f}")))
            .collect::<Vec<_>>()
            .join(", "),
        Err(e) => format!("not listed, the clipboard could not be opened: {e}"),
    };
    format!("clipboard now: sequence {seq}, formats [{formats}], content owned by {owner}, open in {open_in}")
}

/// The program (file name and process id) that owns a window, or "none".
fn program_of(window: windows::core::Result<HWND>) -> String {
    let Ok(window) = window else { return "none".into() };
    if window.0.is_null() {
        return "none".into();
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    match image_name(pid) {
        Some(name) => format!("{name} (pid {pid})"),
        None => format!("a program we could not look up (pid {pid})"),
    }
}

/// The file name of a process's program, without the folder (the folder can hold a user name).
fn image_name(pid: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        let queried = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        queried.ok()?;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        Some(path.rsplit('\\').next().unwrap_or(&path).to_string())
    }
}
