//! Reading text from a clipboard that other programs share.
//!
//! No Windows calls in here, so this is tested on every platform. The Windows
//! clipboard (`win/clipboard.rs`) plugs in through [`Source`].
//!
//! Why it exists. On Windows a program that writes the clipboard and
//! reads it straight back can get "no text" for a moment: right after every change
//! other programs on the PC (clipboard history, a clipboard manager, the remote
//! session's clipboard helper) are told about it, open the clipboard and may
//! rewrite it. The old code asked once and turned any "no text" or any failed
//! read into an empty string, so `set_text("x")` followed at once by `get_text()`
//! could give `""`. The rules here instead:
//!
//! * a clipboard that is busy, or lists text it cannot hand over, is retried for
//!   about a second, and if it never works that is an **error**, not an empty
//!   clipboard;
//! * "no text on the clipboard" is only believed once it holds still: two looks one
//!   step apart that show the same clipboard sequence number (Windows bumps it on
//!   every change), so a clipboard someone is in the middle of rewriting is waited
//!   out, and one that keeps changing for the whole second is an error too.
//!
//! The normal case (text is there at the first look) costs one look and no waiting.

use anyhow::{Result, bail};
use std::fmt;

/// Pause between two looks.
pub const STEP_MS: u64 = 10;
/// Most looks in one read, so a read waits about a second at the very most.
pub const MAX_LOOKS: u32 = 100;

/// What one look at the clipboard showed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Look {
    /// The text.
    Text(String),
    /// The clipboard opened and holds no text (it is empty, or has only a picture or files).
    NoText,
    /// The clipboard lists a text format but handing it over failed.
    Unreadable(String),
    /// The clipboard could not be opened: another program has it open.
    Busy(String),
}

impl fmt::Display for Look {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Look::Text(t) => write!(f, "text ({} chars)", t.chars().count()),
            Look::NoText => write!(f, "no text"),
            Look::Unreadable(why) => write!(f, "unreadable ({why})"),
            Look::Busy(why) => write!(f, "busy ({why})"),
        }
    }
}

/// The Windows error "Thread does not have a clipboard open" (ERROR_CLIPBOARD_NOT_OPEN).
pub const NOT_OPEN: u32 = 1418;
/// How many times one look opens the clipboard again when Windows says it is not open
/// although `OpenClipboard` just said it was. Only this error, never a busy clipboard.
pub const REOPENS: u32 = 2;
/// Pause before such a second open.
pub const REOPEN_PAUSE_MS: u64 = 5;

/// What one open-and-read of the clipboard came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attempt {
    /// A finished look, and the sequence number it saw.
    Done(Look, u32),
    /// The clipboard opened, but reading it said error 1418 (not open). The text is what
    /// Windows said, the number is the sequence number.
    NotOpen(String, u32),
}

/// One look made of up to `1 + REOPENS` opens. `once` opens the clipboard, reads and
/// closes it again. On a Windows test run, the first read right after our own write failed
/// with error 1418 and a fresh open 10 ms later worked, with the same sequence number: the
/// open that Windows had just acknowledged was not usable for reading. Opening again at once
/// is the cheap, exact answer to that and costs nothing when the read works. The returned
/// note (if any) says it happened, so a test report can print a warning and the next run shows
/// whether it still does.
pub fn look_with_reopen(mut once: impl FnMut() -> Attempt, mut pause: impl FnMut(u64)) -> ((Look, u32), Option<String>) {
    let mut first_why: Option<String> = None;
    for n in 0..=REOPENS {
        match once() {
            Attempt::Done(look, seq) => {
                let note = first_why.map(|why| format!("opened again {n} time(s) after: {why}"));
                return ((look, seq), note);
            }
            Attempt::NotOpen(why, seq) => {
                first_why.get_or_insert(why.clone());
                if n == REOPENS {
                    let note = format!("still not open after {REOPENS} more opens: {why}");
                    return ((Look::Unreadable(why), seq), Some(note));
                }
                pause(REOPEN_PAUSE_MS);
            }
        }
    }
    unreachable!("the loop returns on its last turn")
}

/// A clipboard that can be looked at.
pub trait Source {
    /// One look, and the clipboard sequence number at that moment (0 if unknown).
    fn look(&mut self) -> (Look, u32);
    /// Something odd about the look just made (it needed a second open), for the trace.
    fn note(&mut self) -> Option<String> {
        None
    }
    /// Wait `ms` milliseconds.
    fn pause(&mut self, ms: u64);
}

/// Read the text. See the module notes for the rules.
pub fn read_text(src: &mut impl Source) -> Result<String> {
    read_text_traced(src, &mut Vec::new())
}

/// Same as [`read_text`], and writes one short line per look into `trace`
/// (what it saw, with the sequence number), so a test can show what happened.
pub fn read_text_traced(src: &mut impl Source, trace: &mut Vec<String>) -> Result<String> {
    // The sequence number of the last "no text" look, if the look right before was one.
    let mut quiet_since: Option<u32> = None;
    let mut last_trouble: Option<String> = None;
    for n in 0..MAX_LOOKS {
        let (look, seq) = src.look();
        match src.note() {
            Some(note) => trace.push(format!("{look} @{seq} [{note}]")),
            None => trace.push(format!("{look} @{seq}")),
        }
        match look {
            Look::Text(t) => return Ok(t),
            Look::NoText => {
                if quiet_since == Some(seq) {
                    return Ok(String::new());
                }
                quiet_since = Some(seq);
            }
            Look::Unreadable(why) | Look::Busy(why) => {
                last_trouble = Some(why);
                quiet_since = None;
            }
        }
        if n + 1 < MAX_LOOKS {
            src.pause(STEP_MS);
        }
    }
    match last_trouble {
        Some(why) => bail!("could not read the clipboard text in {MAX_LOOKS} tries over about a second: {why}"),
        None => bail!("the clipboard kept changing for about a second, so no text could be read from it"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clipboard that plays back a script, one look at a time; the last entry repeats.
    struct Script {
        looks: Vec<(Look, u32)>,
        at: usize,
        paused_ms: u64,
    }

    impl Script {
        fn new(looks: Vec<(Look, u32)>) -> Self {
            Script { looks, at: 0, paused_ms: 0 }
        }
    }

    impl Source for Script {
        fn look(&mut self) -> (Look, u32) {
            let i = self.at.min(self.looks.len() - 1);
            self.at += 1;
            self.looks[i].clone()
        }
        fn pause(&mut self, ms: u64) {
            self.paused_ms += ms;
        }
    }

    fn text(t: &str) -> Look {
        Look::Text(t.into())
    }

    #[test]
    fn text_at_the_first_look_costs_one_look_and_no_waiting() {
        let mut s = Script::new(vec![(text("a clipboard text"), 7)]);
        assert_eq!(read_text(&mut s).unwrap(), "a clipboard text");
        assert_eq!((s.at, s.paused_ms), (1, 0));
    }

    #[test]
    fn a_clipboard_someone_is_rewriting_is_waited_out_not_read_as_empty() {
        // The shape of the failure seen on Windows: right after our write the clipboard shows
        // no text while another program rewrites it (the sequence number moves),
        // then the text is back.
        let mut s = Script::new(vec![(Look::NoText, 41), (Look::NoText, 42), (Look::NoText, 43), (text("a clipboard text"), 43)]);
        let mut trace = Vec::new();
        assert_eq!(read_text_traced(&mut s, &mut trace).unwrap(), "a clipboard text");
        assert_eq!(trace, ["no text @41", "no text @42", "no text @43", "text (16 chars) @43"]);
    }

    #[test]
    fn no_text_that_holds_still_is_an_empty_clipboard() {
        let mut s = Script::new(vec![(Look::NoText, 9)]);
        assert_eq!(read_text(&mut s).unwrap(), "");
        // Two looks, one pause between them.
        assert_eq!((s.at, s.paused_ms), (2, STEP_MS));
    }

    #[test]
    fn a_busy_look_between_two_no_text_looks_does_not_count_as_holding_still() {
        let mut s = Script::new(vec![(Look::NoText, 5), (Look::Busy("held".into()), 5), (Look::NoText, 5), (Look::NoText, 5)]);
        assert_eq!(read_text(&mut s).unwrap(), "");
        assert_eq!(s.at, 4);
    }

    #[test]
    fn text_listed_but_unreadable_is_retried_then_read() {
        let mut s = Script::new(vec![
            (Look::Unreadable("GetClipboardData failed".into()), 3),
            (Look::Unreadable("GetClipboardData failed".into()), 3),
            (text("hello"), 3),
        ]);
        assert_eq!(read_text(&mut s).unwrap(), "hello");
        assert_eq!(s.at, 3);
    }

    #[test]
    fn text_that_stays_unreadable_is_an_error_not_an_empty_string() {
        let mut s = Script::new(vec![(Look::Unreadable("GetClipboardData failed".into()), 3)]);
        let e = read_text(&mut s).unwrap_err().to_string();
        assert!(e.contains("GetClipboardData failed"), "{e}");
        assert_eq!(s.at, MAX_LOOKS as usize);
        // About a second of waiting in all, and none after the last look.
        assert_eq!(s.paused_ms, STEP_MS * (MAX_LOOKS as u64 - 1));
    }

    #[test]
    fn a_clipboard_that_stays_busy_is_an_error_not_an_empty_string() {
        let mut s = Script::new(vec![(Look::Busy("OpenClipboard: access denied".into()), 0)]);
        let e = read_text(&mut s).unwrap_err().to_string();
        assert!(e.contains("access denied"), "{e}");
    }

    #[test]
    fn a_clipboard_that_never_stops_changing_is_an_error_not_an_empty_string() {
        struct Churn(u32);
        impl Source for Churn {
            fn look(&mut self) -> (Look, u32) {
                self.0 += 1;
                (Look::NoText, self.0)
            }
            fn pause(&mut self, _: u64) {}
        }
        let e = read_text(&mut Churn(0)).unwrap_err().to_string();
        assert!(e.contains("kept changing"), "{e}");
    }

    #[test]
    fn a_read_that_works_opens_the_clipboard_once() {
        let mut opens = 0;
        let (got, note) = look_with_reopen(
            || {
                opens += 1;
                Attempt::Done(text("x"), 4)
            },
            |_| panic!("no pause needed"),
        );
        assert_eq!((got, note, opens), ((text("x"), 4), None, 1));
    }

    #[test]
    fn error_1418_after_a_good_open_is_answered_with_another_open_in_the_same_look() {
        let mut opens = 0;
        let mut paused = 0;
        let (got, note) = look_with_reopen(
            || {
                opens += 1;
                if opens == 1 { Attempt::NotOpen("error 1418".into(), 9) } else { Attempt::Done(text("hello"), 9) }
            },
            |ms| paused += ms,
        );
        assert_eq!(got, (text("hello"), 9));
        assert_eq!((opens, paused), (2, REOPEN_PAUSE_MS));
        assert_eq!(note.unwrap(), "opened again 1 time(s) after: error 1418");
    }

    #[test]
    fn a_clipboard_that_stays_not_open_gives_up_after_the_reopens_and_says_so() {
        let mut opens = 0;
        let (got, note) = look_with_reopen(
            || {
                opens += 1;
                Attempt::NotOpen("error 1418".into(), 9)
            },
            |_| {},
        );
        assert_eq!(opens, 1 + REOPENS);
        assert_eq!(got, (Look::Unreadable("error 1418".into()), 9));
        assert!(note.unwrap().contains("still not open"));
    }

    #[test]
    fn a_reopen_note_shows_in_the_trace() {
        struct Noted(bool);
        impl Source for Noted {
            fn look(&mut self) -> (Look, u32) {
                (text("a clipboard text"), 7)
            }
            fn note(&mut self) -> Option<String> {
                self.0.then(|| "opened again 1 time(s) after: error 1418".to_string())
            }
            fn pause(&mut self, _: u64) {}
        }
        let mut trace = Vec::new();
        read_text_traced(&mut Noted(true), &mut trace).unwrap();
        assert_eq!(trace, ["text (16 chars) @7 [opened again 1 time(s) after: error 1418]"]);
        let mut trace = Vec::new();
        read_text_traced(&mut Noted(false), &mut trace).unwrap();
        assert_eq!(trace, ["text (16 chars) @7"]);
    }

    #[test]
    fn a_text_that_is_really_empty_is_returned_as_text() {
        // Somebody copied an empty string: that is text, and not the same as "no text".
        let mut s = Script::new(vec![(text(""), 2)]);
        assert_eq!(read_text(&mut s).unwrap(), "");
        assert_eq!(s.at, 1);
    }
}
