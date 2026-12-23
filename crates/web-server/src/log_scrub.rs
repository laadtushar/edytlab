//! The server's log never holds a user id (#1361).
//!
//! A user id is the Supabase account's `sub`, a hyphenated UUID, and it
//! reaches log lines in many ways: a `user` field, a message, a folder path
//! (`<data-root>/u/<id>/…`) inside an error, a panic message. Rather than
//! trust every line in every crate to leave it out, the writer every log
//! line passes through replaces each hyphenated UUID in it with a tag,
//! `user:<12 hex>`, the start of an HMAC-SHA256 of the lowercased id under a
//! key drawn at random when the process starts and never written anywhere.
//!
//! - The same person gets the same tag in every line of one process, so two
//!   lines about one person can still be told apart from others while
//!   looking into a problem.
//! - Tags change at every restart, and nothing outside the process can turn
//!   a tag back into an id: the key dies with the process.
//!
//! The server mints no other hyphenated UUIDs (job, project and upload ids
//! are `simple`, 32 hex with no hyphens), so nothing else is touched. A dev
//! user (`--dev-user`, loopback only) is not a UUID and stays readable.

use std::io::{self, Write};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ring::hmac;
use tracing_subscriber::fmt::MakeWriter;

/// Hex digits of the tag: 48 bits, so two of a server's users share one
/// only by a chance far below one in a billion.
const TAG_HEX: usize = 12;

/// Replaces user ids in log text with per-process tags.
pub struct Scrubber {
    key: hmac::Key,
}

impl Scrubber {
    /// A scrubber under a fresh random key.
    pub fn random() -> Self {
        Self::try_random().expect("the system's random source works")
    }

    /// A scrubber with a fresh random key, or `Err` when the system's random
    /// source fails.
    pub fn try_random() -> Result<Self, ring::error::Unspecified> {
        let rng = ring::rand::SystemRandom::new();
        let key = hmac::Key::generate(hmac::HMAC_SHA256, &rng)?;
        Ok(Self { key })
    }

    /// The tag for user id `id` (any case), as written in the log.
    pub fn tag(&self, id: &str) -> String {
        let mac = hmac::sign(&self.key, id.to_ascii_lowercase().as_bytes());
        let mut tag = String::from("user:");
        for byte in &mac.as_ref()[..TAG_HEX / 2] {
            tag.push_str(&format!("{byte:02x}"));
        }
        tag
    }

    /// `text` with every hyphenated UUID replaced by its tag.
    pub fn scrub(&self, text: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(text.len());
        let mut i = 0;
        while i < text.len() {
            if is_uuid_at(text, i) {
                let id = std::str::from_utf8(&text[i..i + UUID_LEN]).expect("ASCII hex");
                out.extend_from_slice(self.tag(id).as_bytes());
                i += UUID_LEN;
            } else {
                out.push(text[i]);
                i += 1;
            }
        }
        out
    }
}

/// `8-4-4-4-12` hex digits.
const UUID_LEN: usize = 36;

/// Whether a hyphenated UUID starts at `i`, whatever comes before or after
/// it: an id right after a hex digit (`u%2F<id>`) is still an id, and no
/// id the server makes without hyphens (node, job, project) can look like
/// one, so there is nothing a boundary rule would protect (#1361).
fn is_uuid_at(text: &[u8], i: usize) -> bool {
    let Some(candidate) = text.get(i..i + UUID_LEN) else {
        return false;
    };
    candidate.iter().enumerate().all(|(n, &b)| match n {
        8 | 13 | 18 | 23 => b == b'-',
        _ => b.is_ascii_hexdigit(),
    })
}

/// The process's scrubber, drawn on first use.
pub fn global() -> &'static Scrubber {
    SCRUBBER.get_or_init(Scrubber::random)
}

static SCRUBBER: OnceLock<Scrubber> = OnceLock::new();

/// Makes the process's key now, so a failing random source stops the server
/// at startup with a message, not with a panic inside the log writer.
/// Call before the subscriber is installed; a second call changes nothing.
pub fn init() -> Result<(), ring::error::Unspecified> {
    if SCRUBBER.get().is_none() {
        let _ = SCRUBBER.set(Scrubber::try_random()?);
    }
    Ok(())
}

/// A `tracing` writer that scrubs each line before it reaches `sink`.
#[derive(Clone)]
pub struct ScrubbingWriter<S> {
    sink: S,
}

impl ScrubbingWriter<StderrSink> {
    /// Log lines to stderr, scrubbed: what `edytlab-server` logs through.
    pub fn stderr() -> Self {
        Self { sink: StderrSink }
    }
}

impl<S> ScrubbingWriter<S> {
    /// Log lines to `sink`, scrubbed (tests read them back).
    pub fn to(sink: S) -> Self {
        Self { sink }
    }
}

/// Where scrubbed text goes.
pub trait Sink: Clone + Send + Sync + 'static {
    /// Writes one event's scrubbed text.
    fn write_all(&self, text: &[u8]);
}

/// The process's stderr.
#[derive(Clone, Copy)]
pub struct StderrSink;

impl Sink for StderrSink {
    fn write_all(&self, text: &[u8]) {
        let _ = io::stderr().lock().write_all(text);
    }
}

/// A shared buffer, for tests.
#[derive(Clone, Default)]
pub struct BufferSink(pub Arc<Mutex<Vec<u8>>>);

impl Sink for BufferSink {
    fn write_all(&self, text: &[u8]) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(text);
    }
}

/// One event's text, gathered whole and scrubbed when it is dropped, so a
/// user id split across two writes is still found.
pub struct EventWriter<S: Sink> {
    sink: S,
    buf: Vec<u8>,
}

impl<S: Sink> Write for EventWriter<S> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.buf.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<S: Sink> Drop for EventWriter<S> {
    fn drop(&mut self) {
        if !self.buf.is_empty() {
            self.sink.write_all(&global().scrub(&self.buf));
        }
    }
}

impl<'a, S: Sink> MakeWriter<'a> for ScrubbingWriter<S> {
    type Writer = EventWriter<S>;

    fn make_writer(&'a self) -> Self::Writer {
        EventWriter {
            sink: self.sink.clone(),
            buf: Vec::new(),
        }
    }
}

/// Makes a panic's message go through the scrubber too: a panic in a
/// request can carry a user's folder path.
pub fn scrub_panics() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|l| format!(" at {}:{}", l.file(), l.line()))
            .unwrap_or_default();
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned());
        match message {
            Some(message) => {
                let line = format!("edytlab-server: panicked{location}: {message}\n");
                StderrSink.write_all(&global().scrub(line.as_bytes()));
            }
            // A payload that is not text holds no id we can see; the
            // default hook says it panicked.
            None => default(info),
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    const DANA: &str = "3f2b1c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d";
    const EVE: &str = "9a8b7c6d-5e4f-4321-abcd-ef0123456789";

    #[test]
    fn a_user_id_becomes_the_same_tag_everywhere_in_one_process() {
        let s = Scrubber::random();
        let line = format!(
            "evicted user={DANA} ; could not write /data/u/{DANA}/cfg/x: denied ; also {EVE}"
        );
        let out = String::from_utf8(s.scrub(line.as_bytes())).unwrap();
        assert!(!out.contains(DANA) && !out.contains(EVE), "{out}");
        let dana = s.tag(DANA);
        assert_eq!(out.matches(&dana).count(), 2, "{out}");
        assert!(out.contains(&format!("/data/u/{dana}/cfg/x")), "{out}");
        assert!(out.contains(&s.tag(EVE)) && s.tag(EVE) != dana, "{out}");
        // Case does not make a second person.
        assert_eq!(s.tag(&DANA.to_ascii_uppercase()), dana);
        assert_eq!(dana.len(), "user:".len() + TAG_HEX);
    }

    #[test]
    fn another_process_gives_another_tag() {
        assert_ne!(Scrubber::random().tag(DANA), Scrubber::random().tag(DANA));
    }

    #[test]
    fn only_hyphenated_uuids_are_touched() {
        let s = Scrubber::random();
        for kept in [
            // A node id (64 hex), a job id (32 hex, no hyphens), a dev user.
            "c02c8fadb1f429b36f21c7fb8e07b81fbb10833ea2d082df0c7e49827c619d01",
            "7523ff0a57b44b2aa11a2b2b17a31e83",
            "test-user-a",
        ] {
            assert_eq!(s.scrub(kept.as_bytes()), kept.as_bytes(), "{kept}");
        }
    }

    #[test]
    fn an_id_is_scrubbed_whatever_surrounds_it() {
        // The security review's cases (#1361): case, a hex digit on either
        // side, URL-encoded, JSON, a quoted path, colour codes.
        let s = Scrubber::random();
        let dana = s.tag(DANA);
        for line in [
            format!("upper {}", DANA.to_ascii_uppercase()),
            format!("adjacent-hex a{DANA}"),
            format!("adjacent-hex {DANA}f"),
            format!("urlenc u%2F{DANA}%2Fcfg"),
            format!("json \"user\":\"{DANA}\""),
            format!("quoted-path \"/data/u/{DANA}/p\""),
            format!("ansi \x1b[3muser\x1b[0m\x1b[2m=\x1b[0m{DANA}"),
        ] {
            let out = String::from_utf8(s.scrub(line.as_bytes())).unwrap();
            assert!(!out.to_ascii_lowercase().contains(DANA), "{out:?}");
            assert!(out.contains(&dana), "{out:?}");
        }
    }

    #[test]
    fn init_keeps_the_key_it_made() {
        init().unwrap();
        let before = global().tag(DANA);
        init().unwrap();
        assert_eq!(global().tag(DANA), before);
    }

    #[test]
    fn an_id_split_across_writes_is_still_scrubbed() {
        let sink = BufferSink::default();
        let writer = ScrubbingWriter::to(sink.clone());
        {
            let mut w = writer.make_writer();
            w.write_all(&DANA.as_bytes()[..10]).unwrap();
            w.write_all(&DANA.as_bytes()[10..]).unwrap();
            w.write_all(b"\n").unwrap();
        }
        let out = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
        assert_eq!(out, format!("{}\n", global().tag(DANA)));
    }
}
