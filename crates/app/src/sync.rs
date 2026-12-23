//! A library sync that signing out can stop.

use anyhow::{ensure, Result};
use farfromthetree_library::{Album, Library, LibrarySource, Playlist, Song, SyncProgress};
use std::sync::atomic::{AtomicBool, Ordering};

/// Syncs `library` and returns its number of songs, or None when `stop` was set meanwhile: then
/// nothing of the account is left in it.
pub fn run(
    library: &mut Library,
    source: &dyn LibrarySource,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(SyncProgress),
) -> Result<Option<usize>> {
    let stopped = || stop.load(Ordering::SeqCst);
    let mut progress = |p| {
        if !stopped() {
            progress(p);
        }
    };
    let result = library.sync(&Stoppable { source, stop }, &mut progress);
    if stopped() {
        // It may have been saving already.
        library.clear()?;
        return Ok(None);
    }
    Ok(Some(result?.songs))
}

/// Fails every fetch that ends after `stop` was set, so that the sync saves nothing.
struct Stoppable<'a> {
    source: &'a dyn LibrarySource,
    stop: &'a AtomicBool,
}

impl Stoppable<'_> {
    fn unless_stopped<T>(&self, fetch: impl FnOnce() -> Result<T>) -> Result<T> {
        ensure!(!self.stop.load(Ordering::SeqCst), "signed out");
        let got = fetch()?;
        ensure!(!self.stop.load(Ordering::SeqCst), "signed out");
        Ok(got)
    }
}

impl LibrarySource for Stoppable<'_> {
    fn songs(&self, progress: &mut dyn FnMut(usize, Option<usize>)) -> Result<Vec<Song>> {
        self.unless_stopped(|| self.source.songs(progress))
    }
    fn albums(&self) -> Result<Vec<Album>> {
        self.unless_stopped(|| self.source.albums())
    }
    fn playlists(&self) -> Result<Vec<Playlist>> {
        self.unless_stopped(|| self.source.playlists())
    }
    fn playlist_tracks(&self, playlist: &Playlist) -> Result<Vec<Song>> {
        self.unless_stopped(|| self.source.playlist_tracks(playlist))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Signs out while the songs, or while the playlists, are being fetched.
    struct Fake<'a> {
        stop: &'a AtomicBool,
        during: &'static str,
    }

    impl Fake<'_> {
        fn at(&self, step: &str) {
            if self.during == step {
                self.stop.store(true, Ordering::SeqCst);
            }
        }
    }

    impl LibrarySource for Fake<'_> {
        fn songs(&self, _: &mut dyn FnMut(usize, Option<usize>)) -> Result<Vec<Song>> {
            self.at("songs");
            Ok(vec![Song { library_id: Some("i.1".into()), name: "One".into(), ..Song::default() }])
        }
        fn albums(&self) -> Result<Vec<Album>> {
            Ok(Vec::new())
        }
        fn playlists(&self) -> Result<Vec<Playlist>> {
            Ok(Vec::new())
        }
        fn playlist_tracks(&self, _: &Playlist) -> Result<Vec<Song>> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn a_sync_nobody_stops_fills_the_library() {
        let stop = AtomicBool::new(false);
        let mut library = farfromthetree_library::open_in_memory().unwrap();
        assert_eq!(run(&mut library, &Fake { stop: &stop, during: "" }, &stop, &mut |_| {}).unwrap(), Some(1));
        assert_eq!(library.song_count().unwrap(), 1);
    }

    #[test]
    fn signing_out_during_the_fetch_leaves_the_library_empty() {
        let stop = AtomicBool::new(false);
        let mut library = farfromthetree_library::open_in_memory().unwrap();
        assert_eq!(run(&mut library, &Fake { stop: &stop, during: "songs" }, &stop, &mut |_| {}).unwrap(), None);
        assert_eq!(library.song_count().unwrap(), 0);
    }

    #[test]
    fn signing_out_while_it_is_being_saved_leaves_the_library_empty() {
        let stop = AtomicBool::new(false);
        let mut library = farfromthetree_library::open_in_memory().unwrap();
        let mut progress = |p: SyncProgress| {
            if p.stage == "done" {
                stop.store(true, Ordering::SeqCst);
            }
        };
        assert_eq!(run(&mut library, &Fake { stop: &stop, during: "" }, &stop, &mut progress).unwrap(), None);
        assert_eq!(library.song_count().unwrap(), 0);
    }
}
