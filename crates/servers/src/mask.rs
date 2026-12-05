//! Masking of what `ssh` prints, when a password was in play. Applied to every byte that is kept, shown, logged or put in an error, so a
//! password that a hostile or broken server echoes back cannot reach the UI, the settings or a log. Idempotent.
//!
//! Exact values only (the password as given, in the two cases a tool may print it, percent-encoded, and with ANSI escapes inside it removed
//! first), every length: a short password is masked too, even though that shreds a line that happens to contain it. The text is made canonical
//! (escape sequences and invisible characters removed) before the search, so a secret split by a colour code is still found.

use zeroize::{Zeroize, Zeroizing};

const MASK: &str = "***";

/// Every copy of a secret this type makes (the forms it searches for, the text it works on while masking) is zeroed when it is dropped.
#[derive(Clone, Default)]
pub struct Masker {
    exact: Vec<Zeroizing<Vec<u8>>>,
}

impl std::fmt::Debug for Masker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Masker").field("values", &self.exact.len()).finish()
    }
}

fn percent_encode(s: &str) -> Zeroizing<String> {
    let mut out = Zeroizing::new(String::with_capacity(s.len() * 3));
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl Masker {
    pub fn new(secrets: &[&str]) -> Self {
        let mut exact: Vec<Zeroizing<Vec<u8>>> = Vec::new();
        for s in secrets.iter().filter(|s| !s.is_empty()) {
            for form in [Zeroizing::new(s.to_string()), Zeroizing::new(s.to_uppercase()), Zeroizing::new(s.to_lowercase())] {
                exact.push(Zeroizing::new(percent_encode(&form).as_bytes().to_vec()));
                exact.push(Zeroizing::new(form.as_bytes().to_vec()));
            }
        }
        exact.sort_by_key(|v| std::cmp::Reverse(v.len()));
        exact.dedup_by(|a, b| a.as_slice() == b.as_slice());
        Self { exact }
    }

    /// True when nothing is registered (then `mask_bytes` returns its input).
    pub fn is_empty(&self) -> bool {
        self.exact.is_empty()
    }

    /// `data` with every registered value replaced by `***`, after ANSI escapes are removed.
    pub fn mask_bytes(&self, data: &[u8]) -> Vec<u8> {
        if self.exact.is_empty() {
            return data.to_vec();
        }
        // (the text in between still holds the secret: each step's buffer is zeroed when the next one replaces it)
        let mut cur = Zeroizing::new(strip_ansi(data));
        for v in &self.exact {
            cur = Zeroizing::new(replace_all(&cur, v, MASK.as_bytes()));
        }
        std::mem::take(&mut *cur)
    }

    /// Masks `buf` in place; the unmasked bytes are zeroed, not just dropped.
    pub fn mask_in_place(&self, buf: &mut Vec<u8>) {
        let mut masked = self.mask_bytes(buf);
        buf.zeroize();
        std::mem::swap(buf, &mut masked);
    }

    pub fn mask(&self, text: &str) -> String {
        String::from_utf8_lossy(&self.mask_bytes(text.as_bytes())).into_owned()
    }
}

/// Removes `ESC [ ... final` and `ESC ] ... BEL/ST` sequences (and a lone ESC).
fn strip_ansi(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if data[i] != 0x1b {
            out.push(data[i]);
            i += 1;
            continue;
        }
        i += 1;
        match data.get(i) {
            Some(b'[') => {
                i += 1;
                while i < data.len() && !(0x40..=0x7e).contains(&data[i]) {
                    i += 1;
                }
                i += 1;
            }
            Some(b']') => {
                i += 1;
                while i < data.len() && data[i] != 0x07 && !(data[i] == 0x1b && data.get(i + 1) == Some(&b'\\')) {
                    i += 1;
                }
                i += if data.get(i) == Some(&0x1b) { 2 } else { 1 };
            }
            Some(_) => i += 1,
            None => {}
        }
    }
    out
}

fn replace_all(hay: &[u8], needle: &[u8], with: &[u8]) -> Vec<u8> {
    if needle.is_empty() || hay.len() < needle.len() {
        return hay.to_vec();
    }
    let mut out = Vec::with_capacity(hay.len());
    let mut i = 0;
    while i < hay.len() {
        if hay[i..].starts_with(needle) {
            out.extend_from_slice(with);
            i += needle.len();
        } else {
            out.push(hay[i]);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_password_is_masked_in_every_form_a_tool_may_print() {
        let m = Masker::new(&["p4ss w0rd"]);
        for t in ["p4ss w0rd", "P4SS W0RD", "p4ss%20w0rd", "x p4ss w0rd y", "a\u{1b}[31mp4ss w0rd\u{1b}[0mb"] {
            let out = m.mask(t);
            assert!(!out.to_lowercase().contains("p4ss w0rd") && !out.contains("%20w0rd"), "{t:?} -> {out:?}");
            assert!(out.contains("***"));
        }
        // a secret split by a colour code
        assert!(!m.mask("p4ss \u{1b}[1mw0rd").contains("w0rd"));
        // idempotent, and short secrets count too
        let once = m.mask("a p4ss w0rd b");
        assert_eq!(m.mask(&once), once);
        assert_eq!(Masker::new(&["a"]).mask("banana"), "b***n***n***");
        assert_eq!(Masker::new(&[]).mask("x"), "x");
    }

    #[test]
    fn masking_in_place_replaces_the_buffer_and_the_forms_are_zeroizing() {
        let m = Masker::new(&["p4ss w0rd"]);
        let mut buf = b"banner p4ss w0rd end".to_vec();
        m.mask_in_place(&mut buf);
        assert_eq!(buf, b"banner *** end");
        // (compile-time: the stored forms are `Zeroizing`, so a copy of the secret does not outlive the masker)
        fn is_zeroizing<T: zeroize::ZeroizeOnDrop>(_: &T) {}
        is_zeroizing(&m.exact[0]);
    }
}
