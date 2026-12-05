//! Bounded, line-framed output: a ring buffer with sequence numbers, `since(seq)` for a poller that missed some lines, and a cancel flag.
//!
//! One helper for everything on a server that produces lines (the health script, a log tail, later the terminal and jobs). It is the same
//! idea as the device `LogHub`: the producer pushes bytes, the ring keeps at most `max_lines` lines and `max_bytes` bytes and counts what it
//! dropped, and a reader asks for what is newer than the last sequence number it saw. Every line is stripped of control characters (an
//! ANSI escape from a server must never reach the UI as markup) and capped in length; a line that is longer than the cap is cut, and the
//! rest of it up to the newline is dropped, so a hostile stream cannot grow the buffer.

use std::collections::VecDeque;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// Defaults used by the callers that do not need their own bounds.
pub const MAX_LINES: usize = 2000;
pub const MAX_BYTES: usize = 1024 * 1024;
pub const MAX_LINE: usize = 4096;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What a reader gets back from [`LineStream::since`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    /// `(seq, text)` of every kept line with `seq >= since`, oldest first.
    pub lines: Vec<(u64, String)>,
    /// Ask with this next time.
    pub next: u64,
    /// Lines that were asked for but are gone (older than the ring keeps).
    pub missed: u64,
    /// Lines dropped since the stream started (ring full).
    pub dropped: u64,
    /// The producer is done.
    pub ended: bool,
    /// [`LineStream::cancel`] was called.
    pub cancelled: bool,
}

struct Ring {
    lines: VecDeque<(u64, String)>,
    bytes: usize,
    next_seq: u64,
    dropped: u64,
    /// The unfinished last line.
    partial: Vec<u8>,
    /// The current line was longer than the cap: drop the rest of it.
    skipping: bool,
}

struct Inner {
    ring: Mutex<Ring>,
    cancel: AtomicBool,
    ended: AtomicBool,
    max_lines: usize,
    max_bytes: usize,
    max_line: usize,
}

/// The shared handle: clone it freely, producer and readers hold one each.
#[derive(Clone)]
pub struct LineStream {
    inner: Arc<Inner>,
}

impl Default for LineStream {
    fn default() -> Self {
        Self::new(MAX_LINES, MAX_BYTES, MAX_LINE)
    }
}

/// The text of a raw line: lossy UTF-8, control characters (also ESC, so no ANSI sequence) replaced by nothing, tabs by a space, cut to `max`
/// characters on a character boundary.
pub fn clean_line(raw: &[u8], max: usize) -> String {
    let text = String::from_utf8_lossy(raw);
    let mut out = String::with_capacity(text.len().min(max));
    for c in text.chars() {
        if out.chars().count() >= max {
            break;
        }
        match c {
            '\t' => out.push(' '),
            // C0 and C1 controls, DEL, and the bidi and zero-width characters that can disguise text
            c if c.is_control() => {}
            '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}' => {}
            c => out.push(c),
        }
    }
    out
}

/// Text that a server controls, for a screen: newlines stay, tabs become a space, every other control character (ESC and so ANSI sequences,
/// DEL, C1) and the bidi and zero-width characters that can disguise text are dropped.
pub fn clean_text(s: &str) -> String {
    s.chars()
        .filter_map(|c| match c {
            '\n' => Some('\n'),
            '\t' => Some(' '),
            c if c.is_control() => None,
            '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}' => None,
            c => Some(c),
        })
        .collect()
}

impl LineStream {
    pub fn new(max_lines: usize, max_bytes: usize, max_line: usize) -> Self {
        Self {
            inner: Arc::new(Inner {
                ring: Mutex::new(Ring {
                    lines: VecDeque::new(),
                    bytes: 0,
                    next_seq: 0,
                    dropped: 0,
                    partial: Vec::new(),
                    skipping: false,
                }),
                cancel: AtomicBool::new(false),
                ended: AtomicBool::new(false),
                max_lines: max_lines.max(1),
                max_bytes: max_bytes.max(64),
                max_line: max_line.max(16),
            }),
        }
    }

    fn commit(&self, r: &mut Ring, raw: &[u8]) {
        let text = clean_line(raw, self.inner.max_line);
        if text.trim().is_empty() {
            return;
        }
        r.bytes += text.len() + 16;
        let seq = r.next_seq;
        r.next_seq += 1;
        r.lines.push_back((seq, text));
        while r.lines.len() > self.inner.max_lines
            || (r.bytes > self.inner.max_bytes && r.lines.len() > 1)
        {
            if let Some((_, old)) = r.lines.pop_front() {
                r.bytes = r.bytes.saturating_sub(old.len() + 16);
                r.dropped += 1;
            }
        }
    }

    /// Frames `bytes` into lines (`\n`, `\r\n` and a lone `\r` end a line). After [`cancel`](Self::cancel) or [`finish`](Self::finish) nothing is kept.
    pub fn push_bytes(&self, bytes: &[u8]) {
        if self.is_cancelled() || self.inner.ended.load(Ordering::SeqCst) {
            return;
        }
        let mut r = lock(&self.inner.ring);
        for &b in bytes {
            if b == b'\n' || b == b'\r' {
                if !r.partial.is_empty() {
                    let line = std::mem::take(&mut r.partial);
                    self.commit(&mut r, &line);
                }
                r.skipping = false;
            } else if r.skipping {
                // dropped up to the newline
            } else if r.partial.len() >= self.inner.max_line * 4 {
                // far over the cap (a line of bytes that clean_line would shorten still bounds the memory here)
                let line = std::mem::take(&mut r.partial);
                self.commit(&mut r, &line);
                r.skipping = true;
            } else {
                r.partial.push(b);
            }
        }
    }

    /// One whole line.
    pub fn push_line(&self, line: &str) {
        if self.is_cancelled() || self.inner.ended.load(Ordering::SeqCst) {
            return;
        }
        let mut r = lock(&self.inner.ring);
        let bytes: Vec<u8> = line.bytes().take(self.inner.max_line * 4).collect();
        self.commit(&mut r, &bytes);
    }

    /// The producer is done; a last unfinished line is kept.
    pub fn finish(&self) {
        let mut r = lock(&self.inner.ring);
        if !r.partial.is_empty() {
            let line = std::mem::take(&mut r.partial);
            self.commit(&mut r, &line);
        }
        self.inner.ended.store(true, Ordering::SeqCst);
    }

    /// Asks the producer to stop and drops what it still sends.
    pub fn cancel(&self) {
        self.inner.cancel.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.cancel.load(Ordering::SeqCst)
    }

    pub fn is_ended(&self) -> bool {
        self.inner.ended.load(Ordering::SeqCst)
    }

    /// The kept lines with `seq >= since`.
    pub fn since(&self, since: u64) -> Chunk {
        let r = lock(&self.inner.ring);
        let first = r.lines.front().map_or(r.next_seq, |(s, _)| *s);
        let lines: Vec<(u64, String)> = r
            .lines
            .iter()
            .filter(|(s, _)| *s >= since)
            .cloned()
            .collect();
        Chunk {
            lines,
            next: r.next_seq,
            missed: first.saturating_sub(since.min(first)),
            dropped: r.dropped,
            ended: self.inner.ended.load(Ordering::SeqCst),
            cancelled: self.is_cancelled(),
        }
    }

    /// Reads `r` to its end, or until [`cancel`](Self::cancel); calls [`finish`](Self::finish) at the end. A blocking read is only checked
    /// against the cancel flag between reads, so the caller closes the pipe (kills the child) to end a stuck one.
    pub fn pump(&self, mut r: impl Read) {
        let mut buf = [0u8; 8192];
        while !self.is_cancelled() {
            match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => self.push_bytes(&buf[..n]),
            }
        }
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_lines_across_chunks_and_line_endings() {
        let s = LineStream::default();
        s.push_bytes(b"one\ntw");
        s.push_bytes(b"o\r\nthree\rfour");
        let c = s.since(0);
        assert_eq!(
            c.lines.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
            ["one", "two", "three"]
        );
        s.finish();
        let c = s.since(0);
        assert_eq!(c.lines.last().unwrap().1, "four");
        assert!(c.ended && !c.cancelled);
    }

    #[test]
    fn since_returns_only_newer_lines_and_counts_what_is_gone() {
        let s = LineStream::new(3, MAX_BYTES, 64);
        for i in 0..6 {
            s.push_line(&format!("l{i}"));
        }
        let c = s.since(0);
        assert_eq!(
            c.lines.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
            [3, 4, 5]
        );
        assert_eq!((c.next, c.missed, c.dropped), (6, 3, 3));
        let c = s.since(5);
        assert_eq!(c.lines, [(5, "l5".to_string())]);
        assert_eq!(c.missed, 0);
        assert!(s.since(6).lines.is_empty());
    }

    #[test]
    fn the_byte_bound_drops_the_oldest_but_keeps_one_line() {
        let s = LineStream::new(100, 200, 100);
        for _ in 0..20 {
            s.push_line(&"x".repeat(90));
        }
        let c = s.since(0);
        assert!(c.lines.len() <= 2 && !c.lines.is_empty());
        assert!(c.dropped >= 18);
    }

    #[test]
    fn controls_escapes_and_bidi_never_reach_a_line_and_long_lines_are_cut() {
        let s = LineStream::new(10, MAX_BYTES, 16);
        s.push_bytes(b"\x1b[31mred\x1b[0m\x07\x00 ok\ttab\n");
        s.push_bytes("a\u{202E}b\u{200B}c\n".as_bytes());
        s.push_bytes(&[b'z'; 10_000]);
        s.push_bytes(b"\nafter\n");
        let t: Vec<String> = s.since(0).lines.into_iter().map(|(_, t)| t).collect();
        assert_eq!(t[0], "[31mred[0m ok ta"); // ESC and BEL removed, then cut at 16 characters
        assert_eq!(t[1], "abc");
        assert_eq!(t[2], "z".repeat(16));
        assert_eq!(t[3], "after");
        assert_eq!(t.len(), 4);
    }

    #[test]
    fn invalid_utf8_is_replaced_not_fatal() {
        let s = LineStream::default();
        s.push_bytes(&[0xff, 0xfe, b'a', b'\n']);
        assert!(s.since(0).lines[0].1.ends_with('a'));
    }

    #[test]
    fn cancel_drops_later_input_and_ends_a_pump() {
        let s = LineStream::default();
        s.push_line("kept");
        s.cancel();
        s.push_line("dropped");
        s.push_bytes(b"dropped\n");
        let c = s.since(0);
        assert_eq!(c.lines.len(), 1);
        assert!(c.cancelled);
        let t = LineStream::default();
        t.pump(&b"a\nb\n"[..]);
        let c = t.since(0);
        assert!(c.ended);
        assert_eq!(c.lines.len(), 2);
        let u = LineStream::default();
        u.cancel();
        u.pump(&b"a\nb\n"[..]);
        assert!(u.since(0).lines.is_empty());
    }

    #[test]
    fn an_empty_or_blank_line_is_not_kept() {
        let s = LineStream::default();
        s.push_bytes(b"\n\n  \n\x1b\n");
        assert!(s.since(0).lines.is_empty());
    }
}
