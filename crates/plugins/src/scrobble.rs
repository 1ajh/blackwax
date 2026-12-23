//! Scrobbling: decides when a song counts as listened to, and keeps what was not sent yet on disk
//! until the service has it.

use crate::{Now, Plugin, Report, Track};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Shorter songs are never scrobbled.
const SHORTEST: f64 = 30.0;
/// Half the song or this many seconds, whichever comes first.
const ENOUGH: f64 = 240.0;
/// The most either service takes at once.
pub const BATCH: usize = 50;
/// Seconds before a failed send is tried again; doubles up to the second.
const RETRY: (f64, f64) = (30.0, 1800.0);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scrobble {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: Option<String>,
    /// Seconds.
    pub duration: u32,
    /// Unix time the song started. With it, a service knows a scrobble it was sent twice.
    pub started: u64,
}

impl Scrobble {
    pub fn new(t: &Track, started: u64) -> Self {
        Scrobble {
            title: t.title.clone(),
            artist: t.artist.clone(),
            album: t.album.clone(),
            album_artist: t.album_artist.clone().filter(|a| !a.is_empty() && *a != t.artist),
            duration: t.duration.round() as u32,
            started,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Sent {
    Done,
    /// Not now: offline, or the service is busy.
    Later(String),
    /// The service will never take this request.
    Refused(String),
    /// The sign-in no longer works.
    SignedOut,
}

pub trait Service: Send + 'static {
    fn now_playing(&mut self, scrobble: &Scrobble) -> Sent;
    fn submit(&mut self, batch: &[Scrobble]) -> Sent;
}

/// The song that plays and how much of it was really heard.
#[derive(Default)]
struct Listening {
    track: Option<Arc<Track>>,
    play: u64,
    started: u64,
    heard: f64,
    last: Option<(f64, f64)>,
    announced: bool,
    counted: bool,
}

impl Listening {
    /// The scrobble this song has just earned, once per play.
    fn update(&mut self, now: &Now) -> Option<Scrobble> {
        if now.play != self.play || now.track != self.track {
            *self = Listening { track: now.track.clone(), play: now.play, started: now.unix, ..Listening::default() };
        }
        let track = self.track.clone()?;
        if let Some((position, at)) = self.last {
            // A skip forward moves the position further than the time that passed; neither counts
            // for more than the other allows.
            self.heard += (now.position - position).min(now.at - at).max(0.0);
        }
        self.last = now.playing.then_some((now.position, now.at));
        let earned = track.duration > SHORTEST && self.heard >= (track.duration / 2.0).min(ENOUGH);
        if !earned || self.counted {
            return None;
        }
        self.counted = true;
        Some(Scrobble::new(&track, self.started))
    }
}

/// What is not sent yet, saved at every change.
struct Backlog {
    path: PathBuf,
    items: Vec<Scrobble>,
}

impl Backlog {
    fn open(path: &Path) -> Self {
        let items = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Backlog { path: path.to_path_buf(), items }
    }

    fn save(&self) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("tmp");
        // On the disk before it takes the old one's place, or a power cut can leave it empty.
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(&serde_json::to_vec(&self.items)?)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, &self.path).context("saving the scrobbles that wait")
    }
}

pub struct Scrobbler<S> {
    service: S,
    listening: Listening,
    backlog: Backlog,
    report: Report,
    /// Nothing is sent before this time, and how long the next wait is.
    not_before: f64,
    wait: f64,
    clock: f64,
    signed_out: bool,
}

impl<S: Service> Scrobbler<S> {
    pub fn new(service: S, backlog: &Path, report: Report) -> Self {
        Scrobbler {
            service,
            listening: Listening::default(),
            backlog: Backlog::open(backlog),
            report,
            not_before: 0.0,
            wait: RETRY.0,
            clock: 0.0,
            signed_out: false,
        }
    }

    fn keep(&self) {
        if let Err(e) = self.backlog.save() {
            (self.report)(&format!("{e:#}"));
        }
    }

    fn send(&mut self) {
        while !self.backlog.items.is_empty() && !self.signed_out && self.clock >= self.not_before {
            let mut n = self.backlog.items.len().min(BATCH);
            let mut sent = self.service.submit(&self.backlog.items[..n]);
            // One bad scrobble must not take the good ones with it: find it by sending one alone.
            if n > 1 && matches!(sent, Sent::Refused(_)) {
                n = 1;
                sent = self.service.submit(&self.backlog.items[..1]);
            }
            match sent {
                Sent::Done => {
                    self.backlog.items.drain(..n);
                    self.keep();
                    self.wait = RETRY.0;
                    (self.report)("Connected");
                }
                Sent::Refused(why) => {
                    let gone = self.backlog.items.remove(0);
                    self.keep();
                    (self.report)(&format!("{} was refused: {why}", gone.title));
                }
                Sent::Later(why) => {
                    self.not_before = self.clock + self.wait;
                    self.wait = (self.wait * 2.0).min(RETRY.1);
                    (self.report)(&format!("{} waiting: {why}", self.backlog.items.len()));
                }
                Sent::SignedOut => self.sign_out(),
            }
        }
    }

    fn sign_out(&mut self) {
        self.signed_out = true;
        (self.report)("Signed out. Connect again to send what waits");
    }
}

impl<S: Service> Plugin for Scrobbler<S> {
    fn update(&mut self, now: &Now) {
        self.clock = now.at;
        if let Some(scrobble) = self.listening.update(now) {
            // Saved before it is sent, so closing or crashing now loses nothing.
            self.backlog.items.push(scrobble);
            self.keep();
            self.send();
        }
        if now.playing && !self.listening.announced && !self.signed_out {
            if let Some(track) = &self.listening.track {
                // A courtesy; when it fails nothing is lost.
                self.listening.announced = true;
                if self.service.now_playing(&Scrobble::new(track, self.listening.started)) == Sent::SignedOut {
                    self.sign_out();
                }
            }
        }
    }

    fn idle(&mut self) {
        self.clock += 1.0;
        self.send();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<(Vec<Sent>, Vec<Vec<String>>, Vec<String>)>>);
    impl Service for Fake {
        fn now_playing(&mut self, s: &Scrobble) -> Sent {
            self.0.lock().unwrap().2.push(s.title.clone());
            Sent::Done
        }
        fn submit(&mut self, batch: &[Scrobble]) -> Sent {
            let mut f = self.0.lock().unwrap();
            f.1.push(batch.iter().map(|s| format!("{}@{}", s.title, s.started)).collect());
            if f.0.is_empty() {
                Sent::Done
            } else {
                f.0.remove(0)
            }
        }
    }

    fn file(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("farfromthetree-{}-{name}.json", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    fn now(title: &str, duration: f64, play: u64, position: f64, at: f64) -> Now {
        let track = Arc::new(Track { title: title.into(), artist: "A".into(), duration, ..Track::default() });
        Now { track: Some(track), play, playing: true, position, at, unix: 1000 + at as u64 }
    }

    /// Plays `seconds` of a song in half-second steps.
    fn listen(l: &mut Listening, duration: f64, seconds: u32) -> Vec<Scrobble> {
        (0..=seconds * 2).filter_map(|i| l.update(&now("t", duration, 1, f64::from(i) / 2.0, f64::from(i) / 2.0))).collect()
    }

    #[test]
    fn a_song_counts_once_after_half_of_it_or_four_minutes() {
        assert_eq!(listen(&mut Listening::default(), 200.0, 99).len(), 0);
        let got = listen(&mut Listening::default(), 200.0, 200);
        assert_eq!((got.len(), got[0].started), (1, 1000));
        assert_eq!(listen(&mut Listening::default(), 1200.0, 239).len(), 0);
        assert_eq!(listen(&mut Listening::default(), 1200.0, 240).len(), 1);
        assert_eq!(listen(&mut Listening::default(), 30.0, 30).len(), 0, "too short");
    }

    #[test]
    fn skipping_ahead_and_pausing_are_not_listening() {
        let mut l = Listening::default();
        for (position, at) in [(0.0, 0.0), (1.0, 1.0), (190.0, 2.0), (191.0, 3.0), (5.0, 4.0), (6.0, 5.0)] {
            assert_eq!(l.update(&now("t", 200.0, 1, position, at)), None);
        }
        assert_eq!(l.heard, 4.0);
        l.update(&Now { playing: false, ..now("t", 200.0, 1, 6.0, 5.0) });
        l.update(&now("t", 200.0, 1, 6.0, 500.0));
        assert_eq!(l.heard, 4.0);
    }

    #[test]
    fn a_repeated_song_is_a_new_play() {
        let mut l = Listening::default();
        assert_eq!(listen(&mut l, 100.0, 100).len(), 1);
        let again: Vec<_> =
            (0..=200).filter_map(|i| l.update(&now("t", 100.0, 2, f64::from(i) / 2.0, 200.0 + f64::from(i) / 2.0))).collect();
        assert_eq!((again.len(), again[0].started), (1, 1200));
    }

    fn played(s: &mut Scrobbler<Fake>, title: &str, play: u64, at: f64) {
        s.update(&now(title, 60.0, play, 0.0, at));
        s.update(&now(title, 60.0, play, 40.0, at + 40.0));
    }

    #[test]
    fn what_could_not_be_sent_survives_a_restart_and_is_sent_once_in_order() {
        let (path, fake) = (file("offline"), Fake::default());
        fake.0.lock().unwrap().0 = vec![Sent::Later("offline".into())];
        let mut s = Scrobbler::new(fake.clone(), &path, Arc::new(|_| {}));
        played(&mut s, "a", 1, 0.0);
        s.idle();
        assert_eq!(fake.0.lock().unwrap().1.len(), 1, "it waits before it tries again");
        drop(s);

        let fake = Fake::default();
        let mut s = Scrobbler::new(fake.clone(), &path, Arc::new(|_| {}));
        played(&mut s, "b", 1, 100.0);
        s.idle();
        assert_eq!(fake.0.lock().unwrap().1, [["a@1000", "b@1100"]]);
        assert_eq!(fake.0.lock().unwrap().2, ["b"]);
        assert!(Backlog::open(&path).items.is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_refused_scrobble_does_not_take_the_others_with_it() {
        let (path, fake) = (file("refused"), Fake::default());
        let refused = || Sent::Refused("bad".into());
        fake.0.lock().unwrap().0 = vec![Sent::Later("offline".into()), refused(), refused()];
        let mut s = Scrobbler::new(fake.clone(), &path, Arc::new(|_| {}));
        played(&mut s, "a", 1, 0.0);
        played(&mut s, "b", 2, 100.0);
        assert_eq!(fake.0.lock().unwrap().1, [vec!["a@1000"], vec!["a@1000", "b@1100"], vec!["a@1000"], vec!["b@1100"]]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_lost_sign_in_keeps_the_scrobbles_and_stops_asking() {
        let (path, fake) = (file("signedout"), Fake::default());
        fake.0.lock().unwrap().0 = vec![Sent::SignedOut];
        let mut s = Scrobbler::new(fake.clone(), &path, Arc::new(|_| {}));
        played(&mut s, "a", 1, 0.0);
        played(&mut s, "b", 2, 100.0);
        assert_eq!(fake.0.lock().unwrap().1.len(), 1);
        assert_eq!(Backlog::open(&path).items.len(), 2);
        let _ = std::fs::remove_file(&path);
    }
}
