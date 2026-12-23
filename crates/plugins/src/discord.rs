//! Discord Rich Presence, through the pipe of the Discord app on this PC. Nothing goes over the
//! network from here; Discord itself shows the song to others.

use crate::{Now, Plugin, Report, Track};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::sync::Arc;

/// Discord ignores more than five changes in twenty seconds.
const BETWEEN: f64 = 4.0;
/// Seconds between looking for a Discord that is not running.
const LOOK_AGAIN: f64 = 15.0;
/// Seconds the shown time may be off before it is sent again: a seek, not rounding.
const OFF: f64 = 2.0;
const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;
const LARGEST: u32 = 64 * 1024;

trait Pipe: Read + Write + Send {}
impl<T: Read + Write + Send> Pipe for T {}

/// What Discord shows: the song and the Unix time it began.
#[derive(Clone, Debug, PartialEq)]
struct Shown {
    track: Arc<Track>,
    began: f64,
}

pub struct Discord {
    app: String,
    pipe: Option<Box<dyn Pipe>>,
    open: fn() -> Option<Box<dyn Pipe>>,
    want: Option<Shown>,
    shown: Option<Shown>,
    clock: f64,
    sent: f64,
    looked: f64,
    report: Report,
}

fn open_pipe() -> Option<Box<dyn Pipe>> {
    (0..10).find_map(|i| {
        let pipe = std::fs::OpenOptions::new().read(true).write(true).open(format!(r"\\.\pipe\discord-ipc-{i}")).ok()?;
        Some(Box::new(pipe) as Box<dyn Pipe>)
    })
}

impl Discord {
    /// `app` is the application id Discord shows the song under.
    pub fn new(app: &str, report: Report) -> Self {
        let never = f64::NEG_INFINITY;
        Discord { app: app.into(), pipe: None, open: open_pipe, want: None, shown: None, clock: 0.0, sent: never, looked: never, report }
    }

    fn sync(&mut self) {
        if self.want == self.shown || self.clock - self.sent < BETWEEN {
            return;
        }
        if self.pipe.is_none() {
            if self.want.is_none() {
                self.shown = None;
                return;
            }
            if self.clock - self.looked < LOOK_AGAIN {
                return;
            }
            self.looked = self.clock;
            self.pipe = (self.open)();
            let Some(pipe) = &mut self.pipe else {
                (self.report)("Discord is not running");
                return;
            };
            if let Err(e) = exchange(pipe, HANDSHAKE, &json!({ "v": 1, "client_id": self.app })) {
                (self.report)(&format!("Discord: {e:#}"));
                self.pipe = None;
                return;
            }
            (self.report)("Connected");
        }
        self.sent = self.clock;
        let message = activity(self.want.as_ref(), std::process::id(), self.sent);
        match self.pipe.as_mut().map(|p| exchange(p, FRAME, &message)) {
            Some(Ok(())) => self.shown = self.want.clone(),
            // Discord closed: it is looked for again, and has forgotten the song.
            _ => (self.pipe, self.shown) = (None, None),
        }
    }
}

/// Discord wants its texts to be 2 to 128 characters long.
fn text(s: &str) -> String {
    let mut s: String = s.chars().take(128).collect();
    while s.chars().count() < 2 {
        s.push('\u{2800}');
    }
    s
}

fn activity(shown: Option<&Shown>, pid: u32, nonce: f64) -> Value {
    let activity = shown.map(|s| {
        let mut a = json!({
            "type": 2,
            "details": text(&s.track.title),
            "state": text(&s.track.artist),
            "timestamps": { "start": (s.began * 1000.0) as u64, "end": ((s.began + s.track.duration) * 1000.0) as u64 },
        });
        if !s.track.album.is_empty() {
            a["assets"] = json!({ "large_image": "logo", "large_text": text(&s.track.album) });
        }
        a
    });
    json!({ "cmd": "SET_ACTIVITY", "nonce": nonce.to_string(), "args": { "pid": pid, "activity": activity } })
}

/// Sends one message and reads the answer: a kind, a length, then JSON.
fn exchange(pipe: &mut Box<dyn Pipe>, kind: u32, body: &Value) -> Result<()> {
    let body = body.to_string();
    let mut frame = Vec::with_capacity(8 + body.len());
    frame.extend(kind.to_le_bytes());
    frame.extend((body.len() as u32).to_le_bytes());
    frame.extend(body.as_bytes());
    pipe.write_all(&frame).context("writing")?;
    let mut head = [0; 8];
    pipe.read_exact(&mut head).context("reading")?;
    let word = |i: usize| u32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
    let (kind, len) = (word(0), word(4));
    if len > LARGEST {
        bail!("an answer of {len} bytes");
    }
    let mut answer = vec![0; len as usize];
    pipe.read_exact(&mut answer).context("reading")?;
    if kind == CLOSE {
        let why: Value = serde_json::from_slice(&answer).unwrap_or_default();
        bail!("{}", why["message"].as_str().unwrap_or("it closed the connection"));
    }
    Ok(())
}

impl Plugin for Discord {
    fn update(&mut self, now: &Now) {
        self.clock = now.at;
        let began = now.unix as f64 - now.position;
        self.want = now.track.as_ref().filter(|_| now.playing).map(|track| match &self.want {
            Some(w) if w.track == *track && (w.began - began).abs() < OFF => w.clone(),
            _ => Shown { track: track.clone(), began },
        });
        self.sync();
    }

    fn idle(&mut self) {
        self.clock += 1.0;
        self.sync();
    }

    fn stop(&mut self) {
        // Closing the pipe takes the song off the profile.
        self.pipe = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static SENT: Mutex<Vec<Value>> = Mutex::new(Vec::new());

    /// Answers every message with an empty one.
    struct Fake(Vec<u8>);
    impl Write for Fake {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            assert_eq!(u32::from_le_bytes(b[4..8].try_into().unwrap()) as usize, b.len() - 8);
            SENT.lock().unwrap().push(serde_json::from_slice(&b[8..]).unwrap());
            self.0.extend([1, 0, 0, 0, 2, 0, 0, 0, b'{', b'}']);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Read for Fake {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            let n = out.len().min(self.0.len());
            out[..n].copy_from_slice(&self.0[..n]);
            self.0.drain(..n);
            Ok(n)
        }
    }

    #[test]
    fn the_song_is_shown_once_moves_with_a_seek_and_goes_when_paused() {
        let mut d = Discord::new("42", Arc::new(|_| {}));
        d.open = || Some(Box::new(Fake(Vec::new())));
        let track = Arc::new(Track { title: "T".into(), artist: "Artist".into(), album: "L".into(), duration: 100.0, ..Track::default() });
        let mut at = |second: u64, position: f64, playing: bool| {
            d.update(&Now { track: Some(track.clone()), play: 1, playing, position, at: second as f64, unix: 1000 + second });
            std::mem::take(&mut *SENT.lock().unwrap())
        };
        let first = at(0, 0.0, true);
        assert_eq!((first.len(), &first[0]["client_id"]), (2, &json!("42")));
        let a = &first[1]["args"]["activity"];
        assert_eq!((&a["type"], &a["state"], &a["timestamps"]["end"]), (&json!(2), &json!("Artist"), &json!(1_100_000)));
        assert_eq!(a["details"].as_str().unwrap().chars().count(), 2, "one letter is too short for Discord");
        assert_eq!(at(5, 5.4, true).len(), 0, "nothing changed");
        assert_eq!(at(10, 60.0, true)[0]["args"]["activity"]["timestamps"]["start"], 950_000);
        assert_eq!(at(11, 61.0, false).len(), 0, "too soon after the last");
        assert!(at(15, 61.0, false)[0]["args"]["activity"].is_null());
    }
}
