//! The library thread: every disk read behind the list happens here, never on the UI thread.
//! Requests that a newer one has overtaken (a letter typed, a screen scrolled past) are dropped.

use blackwax_library::{Library, Song, SongSort};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;

/// Rows per page handed to the list.
pub const PAGE: usize = 128;
/// The most songs one search lists.
const SEARCH_LIMIT: usize = 1000;

#[derive(Clone, Debug, PartialEq)]
pub enum View {
    Songs(SongSort),
    Search(String),
    Playlist(String),
}

#[derive(Debug)]
pub enum Ask {
    /// List this from now on; `generation` tells its answers from older ones.
    Show { generation: u64, view: View },
    Page { generation: u64, page: usize },
    /// Play row `index` of what is shown.
    Play { index: usize },
    /// The library changed: open it again.
    Reload,
}

#[derive(Debug)]
pub enum Answer {
    Shown { generation: u64, count: usize, first: Vec<Song> },
    Page { generation: u64, page: usize, songs: Vec<Song> },
    /// The song to play, before its list is read.
    Play(Arc<Song>),
    Around { songs: Vec<Arc<Song>>, index: usize },
    Playlists(Vec<(String, String)>),
    Failed(String),
}

/// Answers until every sender is gone.
pub fn run(open: impl Fn() -> anyhow::Result<Library>, asks: Receiver<Ask>, answer: impl Fn(Answer)) {
    let mut worker = Worker { library: None, generation: 0, view: View::Songs(SongSort::Name), held: Vec::new() };
    let mut library_wanted = true;
    while let Ok(first) = asks.recv() {
        let mut batch = vec![first];
        batch.extend(asks.try_iter());
        for ask in current(batch) {
            if matches!(ask, Ask::Reload) {
                library_wanted = true;
            }
            if std::mem::take(&mut library_wanted) {
                worker.library = None;
                match open() {
                    Ok(library) => worker.library = Some(library),
                    Err(e) => answer(Answer::Failed(format!("The library did not open: {e:#}"))),
                }
            }
            if let Err(e) = worker.handle(ask, &answer) {
                answer(Answer::Failed(format!("Reading the library failed: {e:#}")));
            }
        }
    }
}

/// Starts [`run`] on its own thread.
pub fn spawn(answer: impl Fn(Answer) + Send + 'static) -> Sender<Ask> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("library".into())
        .spawn(move || run(|| blackwax_library::open(&blackwax_library::default_path()), rx, answer))
        .expect("starting the library thread");
    tx
}

/// What of a batch still matters: the last view only, no pages of an earlier one, and the newest
/// pages (what is on screen now) first.
fn current(batch: Vec<Ask>) -> Vec<Ask> {
    let last_show = batch.iter().rposition(|a| matches!(a, Ask::Show { .. }));
    let (mut rest, mut pages) = (Vec::new(), Vec::new());
    for (i, ask) in batch.into_iter().enumerate() {
        match ask {
            Ask::Show { .. } if Some(i) != last_show => {}
            Ask::Page { .. } if last_show.is_some_and(|s| i < s) => {}
            Ask::Page { .. } => pages.push(ask),
            ask => rest.push(ask),
        }
    }
    rest.extend(pages.into_iter().rev());
    rest
}

struct Worker {
    library: Option<Library>,
    generation: u64,
    view: View,
    /// The rows of a search or playlist; the full song list stays on disk.
    held: Vec<Arc<Song>>,
}

impl Worker {
    fn handle(&mut self, ask: Ask, answer: &impl Fn(Answer)) -> anyhow::Result<()> {
        let Some(library) = &self.library else { return Ok(()) };
        match ask {
            Ask::Show { generation, view } => {
                self.held = match &view {
                    View::Songs(_) => Vec::new(),
                    View::Search(q) => shared(library.search(q, SEARCH_LIMIT)?),
                    View::Playlist(id) => shared(library.playlist_songs(id)?),
                };
                (self.generation, self.view) = (generation, view);
                let count = match self.view {
                    View::Songs(_) => library.song_count()?,
                    _ => self.held.len(),
                };
                answer(Answer::Shown { generation, count, first: self.rows(library, 0, PAGE)? });
            }
            Ask::Page { generation, page } if generation == self.generation => {
                let songs = self.rows(library, page * PAGE, PAGE)?;
                answer(Answer::Page { generation, page, songs });
            }
            Ask::Page { .. } => {}
            Ask::Play { index } => {
                let Some(song) = self.rows(library, index, 1)?.pop() else { return Ok(()) };
                answer(Answer::Play(Arc::new(song)));
                let songs = match self.view {
                    View::Songs(sort) => shared(library.songs(sort, 0, usize::MAX)?),
                    _ => self.held.clone(),
                };
                answer(Answer::Around { songs, index });
            }
            Ask::Reload => {
                let lists = library.playlists()?;
                answer(Answer::Playlists(lists.into_iter().filter_map(|p| Some((p.library_id.or(p.catalog_id)?, p.name))).collect()));
            }
        }
        Ok(())
    }

    fn rows(&self, library: &Library, from: usize, n: usize) -> anyhow::Result<Vec<Song>> {
        match self.view {
            View::Songs(sort) => library.songs(sort, from, n),
            _ => Ok(self.held.iter().skip(from).take(n).map(|s| (**s).clone()).collect()),
        }
    }
}

fn shared(songs: Vec<Song>) -> Vec<Arc<Song>> {
    songs.into_iter().map(Arc::new).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use blackwax_library::{Album, LibrarySource, Playlist};
    use std::cell::RefCell;

    struct Fake;
    impl LibrarySource for Fake {
        fn songs(&self, _: &mut dyn FnMut(usize, Option<usize>)) -> anyhow::Result<Vec<Song>> {
            Ok((0..300).map(|i| Song { library_id: Some(format!("i.{i}")), catalog_id: Some(i.to_string()), name: format!("Song {i:03}"), ..Song::default() }).collect())
        }
        fn albums(&self) -> anyhow::Result<Vec<Album>> {
            Ok(Vec::new())
        }
        fn playlists(&self) -> anyhow::Result<Vec<Playlist>> {
            Ok(Vec::new())
        }
        fn playlist_tracks(&self, _: &Playlist) -> anyhow::Result<Vec<Song>> {
            Ok(Vec::new())
        }
    }

    fn answers(asks: Vec<Ask>) -> Vec<Answer> {
        let (tx, rx) = std::sync::mpsc::channel();
        asks.into_iter().for_each(|a| tx.send(a).unwrap());
        drop(tx);
        let got = RefCell::new(Vec::new());
        let open = || {
            let mut library = blackwax_library::open_in_memory()?;
            library.sync(&Fake, &mut |_| {})?;
            Ok(library)
        };
        run(open, rx, |a| got.borrow_mut().push(a));
        got.into_inner()
    }

    fn show(generation: u64, view: View) -> Ask {
        Ask::Show { generation, view }
    }

    #[test]
    fn a_view_answers_with_its_size_and_first_page_then_pages() {
        let got = answers(vec![show(1, View::Songs(SongSort::Name)), Ask::Page { generation: 1, page: 2 }]);
        let [Answer::Shown { generation: 1, count: 300, first }, Answer::Page { page: 2, songs, .. }] = &got[..] else {
            panic!("{got:?}")
        };
        assert_eq!((first.len(), first[0].name.as_str()), (PAGE, "Song 000"));
        assert_eq!((songs.len(), songs[0].name.as_str()), (300 - 2 * PAGE, "Song 256"));
    }

    #[test]
    fn only_the_latest_view_and_its_newest_pages_are_read() {
        let got = current(vec![
            show(1, View::Search("a".into())),
            Ask::Page { generation: 1, page: 1 },
            show(2, View::Search("ab".into())),
            Ask::Page { generation: 2, page: 1 },
            Ask::Page { generation: 2, page: 9 },
        ]);
        assert!(matches!(&got[..], [Ask::Show { generation: 2, .. }, Ask::Page { page: 9, .. }, Ask::Page { page: 1, .. }]), "{got:?}");
    }

    #[test]
    fn playing_a_row_gives_the_song_first_and_then_its_list() {
        let got = answers(vec![show(1, View::Search("song 29".into())), Ask::Play { index: 3 }]);
        let [Answer::Shown { count: 10, .. }, Answer::Play(song), Answer::Around { songs, index: 3 }] = &got[..] else {
            panic!("{got:?}")
        };
        assert_eq!(songs.len(), 10);
        assert_eq!(songs[3], *song);
        // A row that is gone by now plays nothing.
        assert_eq!(answers(vec![show(1, View::Search("song 29".into())), Ask::Play { index: 99 }]).len(), 1);
    }
}
