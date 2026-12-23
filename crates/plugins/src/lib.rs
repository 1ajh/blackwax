//! Plugins: things that react to what plays. Each is compiled in, runs on a thread of its own and
//! is told what plays through a short queue, so a slow or stuck one cannot hold up the player.
//!
//! To add one: implement [`Plugin`], then start it with [`start`] where the app starts the others.

pub mod discord;
pub mod lastfm;
pub mod listenbrainz;
pub mod scrobble;

use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: Option<String>,
    /// Seconds.
    pub duration: f64,
}

/// Everything about this moment. Always the whole of it, never only what changed: a plugin that
/// missed one is right again at the next.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Now {
    /// None when nothing plays.
    pub track: Option<Arc<Track>>,
    /// Goes up each time a song starts from its beginning, so a repeated song is a new play.
    pub play: u64,
    pub playing: bool,
    /// Seconds into the song.
    pub position: f64,
    /// Seconds on a clock that only goes forward.
    pub at: f64,
    /// The same moment as Unix time.
    pub unix: u64,
}

pub trait Plugin: Send + 'static {
    fn update(&mut self, now: &Now);
    /// Called about once a second when nothing else happens.
    fn idle(&mut self) {}
    /// Called once when the plugin is switched off or Farfromthetree closes.
    fn stop(&mut self) {}
}

/// Tells the user how a plugin is doing, in a few words.
pub type Report = Arc<dyn Fn(&str) + Send + Sync>;

/// For the services' requests: only to their own hosts, and saying no more than the program's name.
fn agent(hosts: &'static [&'static str]) -> ureq::Agent {
    farfromthetree_net::agent(hosts, concat!("Farfromthetree/", env!("CARGO_PKG_VERSION")), Duration::from_secs(20))
}

const QUEUE: usize = 32;
const IDLE: Duration = Duration::from_secs(1);

/// A running plugin; dropping it switches the plugin off.
pub struct Handle(SyncSender<Now>);

impl Handle {
    /// Never waits. False when the plugin has ended.
    pub fn update(&self, now: &Now) -> bool {
        !matches!(self.0.try_send(now.clone()), Err(TrySendError::Disconnected(_)))
    }
}

pub fn start(name: &str, mut plugin: impl Plugin) -> std::io::Result<Handle> {
    let (tx, rx) = sync_channel::<Now>(QUEUE);
    std::thread::Builder::new().name(format!("plugin {name}")).spawn(move || {
        loop {
            match rx.recv_timeout(IDLE) {
                Ok(now) => plugin.update(&now),
                Err(RecvTimeoutError::Timeout) => plugin.idle(),
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        plugin.stop();
    })?;
    Ok(Handle(tx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::time::Instant;

    struct Stuck(Receiver<()>, Sender<u64>);
    impl Plugin for Stuck {
        fn update(&mut self, now: &Now) {
            let _ = self.0.recv();
            let _ = self.1.send(now.play);
        }
        fn stop(&mut self) {
            let _ = self.1.send(999);
        }
    }

    #[test]
    fn a_stuck_plugin_never_holds_up_the_player_and_is_stopped_when_dropped() {
        let (go, wait) = channel();
        let (told, seen) = channel();
        let handle = start("stuck", Stuck(wait, told)).unwrap();
        let began = Instant::now();
        for play in 0..10_000 {
            assert!(handle.update(&Now { play, ..Now::default() }));
        }
        assert!(began.elapsed() < Duration::from_secs(1), "{:?}", began.elapsed());
        drop(handle);
        drop(go);
        let got: Vec<u64> = seen.iter().collect();
        assert_eq!((got[0], *got.last().unwrap()), (0, 999));
        assert!(got.len() <= QUEUE + 2, "only the queue was kept: {}", got.len());
    }
}
