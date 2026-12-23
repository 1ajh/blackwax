//! The library thread: every disk read behind the list happens here, never on the UI thread.
//! Requests that a newer one has overtaken (a letter typed, a screen scrolled past) are dropped.

use farfromthetree_library::{fold, Album, Artist, Library, Playlist, Song, SongSort};
use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;

/// Rows per page handed to the list.
pub const PAGE: usize = 128;
/// The most songs one search lists.
const SEARCH_LIMIT: usize = 1000;

#[derive(Clone, Debug, PartialEq)]
pub enum View {
    Songs(SongSort),
    Albums,
    Artists,
    Search(String),
    SearchAlbums(String),
    SearchArtists(String),
    Playlist(String),
    Album(Album),
    /// Every library song filed under this name.
    Artist(String),
    /// Apple Music's recommendations, shown as shelves by [`crate::home`] and not in the list.
    Home,
    /// The rest come from Apple Music, by [`crate::catalog`].
    Online(String),
    OnlineAlbum(String),
    OnlineArtist(String),
    OnlinePlaylist(String),
    /// The page of the album or artist of the catalogue song with this id, and what the library
    /// files them under.
    SongAlbum(String, Album),
    SongArtist(String, String),
    /// The page of the artist of the catalogue album with this id.
    AlbumArtist(String),
    /// The page of the artist with exactly this name.
    NamedArtist(String),
}

/// What a name in the list leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Album,
    Artist,
}

impl View {
    pub fn is_online(&self) -> bool {
        use View::*;
        matches!(
            self,
            Online(_)
                | OnlineAlbum(_)
                | OnlineArtist(_)
                | OnlinePlaylist(_)
                | SongAlbum(..)
                | SongArtist(..)
                | AlbumArtist(_)
                | NamedArtist(_)
        )
    }

    /// What the library has of a page Apple Music may not.
    pub fn in_library(&self) -> Option<View> {
        match self {
            View::SongAlbum(_, album) => Some(View::Album(album.clone())),
            View::SongArtist(_, name) => Some(View::Artist(name.clone())),
            _ => None,
        }
    }

    /// Apple Music's page of what the library shows a part of.
    pub fn whole(&self) -> Option<View> {
        match self {
            View::Album(a) => a.catalog_id.clone().map(View::OnlineAlbum),
            View::Artist(name) => Some(View::NamedArtist(name.clone())),
            _ => None,
        }
    }
}

fn titled(name: &str, artist: &str) -> String {
    if artist.is_empty() {
        name.to_string()
    } else {
        format!("{name} - {artist}")
    }
}

/// Where the names of a song lead, and the title there. An upload, which Apple Music does not know,
/// leads to what the library has.
pub fn song_link(s: &Song, to: Link) -> Option<(View, String)> {
    let id = s.catalog_id.clone();
    match to {
        Link::Artist if s.artist.is_empty() => None,
        Link::Artist => Some(match id {
            Some(id) => (View::SongArtist(id, filed_under(s).to_string()), s.artist.clone()),
            None => (View::Artist(filed_under(s).to_string()), filed_under(s).to_string()),
        }),
        Link::Album if s.album.is_empty() => None,
        Link::Album => {
            let album = Album { name: s.album.clone(), artist: filed_under(s).to_string(), ..Album::default() };
            let view = match id {
                Some(id) => View::SongAlbum(id, album),
                None => View::Album(album),
            };
            Some((view, titled(&s.album, filed_under(s))))
        }
    }
}

/// One row of the list.
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Song(Arc<Song>),
    Album(Album),
    /// With the number of library songs, 0 when unknown.
    Artist(Artist, usize),
    Playlist(Playlist),
    Heading(String),
}

impl Line {
    fn song(&self) -> Option<&Arc<Song>> {
        match self {
            Line::Song(s) => Some(s),
            _ => None,
        }
    }

    /// Where a name in the row leads.
    pub fn link(&self, to: Link) -> Option<(View, String)> {
        match (self, to) {
            (Line::Song(s), to) => song_link(s, to),
            (Line::Album(a), Link::Artist) if !a.artist.is_empty() => {
                Some((a.catalog_id.clone().map_or_else(|| View::NamedArtist(a.artist.clone()), View::AlbumArtist), a.artist.clone()))
            }
            _ => None,
        }
    }

    /// What opening the row shows, and its title. None for songs and headings.
    pub fn opens(&self) -> Option<(View, String)> {
        match self {
            Line::Song(_) | Line::Heading(_) => None,
            Line::Album(a) => Some((
                match (&a.library_id, &a.catalog_id) {
                    (None, Some(id)) => View::OnlineAlbum(id.clone()),
                    _ => View::Album(a.clone()),
                },
                titled(&a.name, &a.artist),
            )),
            Line::Artist(a, _) => {
                let view = a.catalog_id.clone().map_or_else(|| View::Artist(a.name.clone()), View::OnlineArtist);
                Some((view, a.name.clone()))
            }
            Line::Playlist(p) => {
                let view = match (&p.library_id, &p.catalog_id) {
                    (Some(id), _) => View::Playlist(id.clone()),
                    (None, Some(id)) => View::OnlinePlaylist(id.clone()),
                    (None, None) => return None,
                };
                Some((view, p.name.clone()))
            }
        }
    }
}

#[derive(Debug)]
pub enum Ask {
    /// List this from now on; `generation` tells its answers from older ones.
    Show {
        generation: u64,
        view: View,
    },
    Page {
        generation: u64,
        page: usize,
    },
    /// Show these, fetched elsewhere.
    Hold {
        generation: u64,
        view: View,
        lines: Vec<Line>,
    },
    /// Play row `index` of what is shown, or open it.
    Open {
        index: usize,
    },
    /// Open the album or artist named in row `index`.
    Follow {
        index: usize,
        to: Link,
    },
    /// Queue row `index`: its song, or the songs in it.
    Enqueue {
        index: usize,
        next: bool,
    },
    /// The library changed: open it again.
    Reload,
    /// Signed out: empty the library.
    Forget,
}

#[derive(Debug)]
pub enum Answer {
    Shown {
        generation: u64,
        count: usize,
        first: Vec<Line>,
    },
    Page {
        generation: u64,
        page: usize,
        lines: Vec<Line>,
    },
    /// The song to play, before its list is read.
    Play(Arc<Song>),
    Around {
        songs: Vec<Arc<Song>>,
        index: usize,
    },
    Open {
        view: View,
        title: String,
    },
    Enqueue {
        songs: Vec<Arc<Song>>,
        next: bool,
    },
    Playlists(Vec<(String, String)>),
    /// The library has no songs.
    Empty,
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
            if matches!(ask, Ask::Reload) || (matches!(ask, Ask::Forget) && worker.library.is_none()) {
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
        .spawn(move || run(|| farfromthetree_library::open(&farfromthetree_library::default_path()), rx, answer))
        .expect("starting the library thread");
    tx
}

/// What of a batch still matters: the last view only, no pages of an earlier one, and the newest
/// pages (what is on screen now) first.
fn current(batch: Vec<Ask>) -> Vec<Ask> {
    let last_show = batch.iter().rposition(|a| matches!(a, Ask::Show { .. } | Ask::Hold { .. }));
    let (mut rest, mut pages) = (Vec::new(), Vec::new());
    for (i, ask) in batch.into_iter().enumerate() {
        match ask {
            Ask::Show { .. } | Ask::Hold { .. } if Some(i) != last_show => {}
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
    /// The rows of anything but the full song list, which stays on disk.
    held: Vec<Line>,
}

impl Worker {
    fn handle(&mut self, ask: Ask, answer: &impl Fn(Answer)) -> anyhow::Result<()> {
        if let (Ask::Forget, Some(library)) = (&ask, &mut self.library) {
            self.held.clear();
            library.clear()?;
        }
        let Some(library) = &self.library else { return Ok(()) };
        match ask {
            Ask::Show { generation, view } => {
                self.held = match &view {
                    View::Songs(_) => Vec::new(),
                    View::Albums => library.albums(0, usize::MAX)?.into_iter().map(Line::Album).collect(),
                    View::Artists => artists(library.songs(SongSort::Artist, 0, usize::MAX)?),
                    View::Search(q) => songs(library.search(q, SEARCH_LIMIT)?),
                    View::SearchAlbums(q) => library.search_albums(q, SEARCH_LIMIT)?.into_iter().map(Line::Album).collect(),
                    View::SearchArtists(q) => library.search_artists(q, SEARCH_LIMIT)?.into_iter().map(|a| Line::Artist(a, 0)).collect(),
                    View::Playlist(id) => songs(library.playlist_songs(id)?),
                    View::Album(album) => songs(library.album_songs(album)?),
                    View::Artist(name) => songs(artist_songs(library, name)?),
                    _ => Vec::new(),
                };
                (self.generation, self.view) = (generation, view);
                self.shown(library, answer)?;
            }
            Ask::Hold { generation, view, lines } => {
                (self.generation, self.view, self.held) = (generation, view, lines);
                self.shown(library, answer)?;
            }
            Ask::Page { generation, page } if generation == self.generation => {
                let lines = self.rows(library, page * PAGE, PAGE)?;
                answer(Answer::Page { generation, page, lines });
            }
            Ask::Page { .. } => {}
            Ask::Open { index } => {
                let Some(line) = self.rows(library, index, 1)?.pop() else { return Ok(()) };
                if let Some((view, title)) = line.opens() {
                    answer(Answer::Open { view, title });
                } else if let Line::Song(song) = line {
                    answer(Answer::Play(song));
                    let (songs, index) = match self.view {
                        View::Songs(sort) => (library.songs(sort, 0, usize::MAX)?.into_iter().map(Arc::new).collect(), index),
                        _ => (self.held_songs(), self.held[..index].iter().filter(|l| l.song().is_some()).count()),
                    };
                    answer(Answer::Around { songs, index });
                }
            }
            Ask::Follow { index, to } => {
                if let Some((view, title)) = self.rows(library, index, 1)?.pop().and_then(|l| l.link(to)) {
                    answer(Answer::Open { view, title });
                }
            }
            Ask::Enqueue { index, next } => {
                let songs = match self.rows(library, index, 1)?.pop() {
                    Some(Line::Song(song)) => vec![song],
                    Some(Line::Album(album)) if album.library_id.is_some() => arcs(library.album_songs(&album)?),
                    Some(Line::Playlist(Playlist { library_id: Some(id), .. })) => arcs(library.playlist_songs(&id)?),
                    Some(Line::Artist(Artist { catalog_id: None, name, .. }, _)) => arcs(artist_songs(library, &name)?),
                    Some(Line::Heading(_)) | None => return Ok(()),
                    Some(_) => {
                        answer(Answer::Failed("Open it first, then queue its songs".into()));
                        return Ok(());
                    }
                };
                answer(Answer::Enqueue { songs, next });
            }
            ask @ (Ask::Reload | Ask::Forget) => {
                let lists = library.playlists()?;
                answer(Answer::Playlists(lists.into_iter().filter_map(|p| Some((p.library_id.or(p.catalog_id)?, p.name))).collect()));
                if matches!(ask, Ask::Reload) && library.song_count()? == 0 {
                    answer(Answer::Empty);
                }
            }
        }
        Ok(())
    }

    fn shown(&self, library: &Library, answer: &impl Fn(Answer)) -> anyhow::Result<()> {
        let count = match self.view {
            View::Songs(_) => library.song_count()?,
            _ => self.held.len(),
        };
        answer(Answer::Shown { generation: self.generation, count, first: self.rows(library, 0, PAGE)? });
        Ok(())
    }

    fn rows(&self, library: &Library, from: usize, n: usize) -> anyhow::Result<Vec<Line>> {
        match self.view {
            View::Songs(sort) => Ok(songs(library.songs(sort, from, n)?)),
            _ => Ok(self.held.iter().skip(from).take(n).cloned().collect()),
        }
    }

    fn held_songs(&self) -> Vec<Arc<Song>> {
        self.held.iter().filter_map(|l| l.song().cloned()).collect()
    }
}

/// The name a song's artist is listed under: its album's artist, so guests do not each get a row.
fn filed_under(s: &Song) -> &str {
    s.album_artist.as_deref().filter(|a| !a.is_empty()).unwrap_or(&s.artist)
}

/// One line per artist, however their name is written, in order of the name.
fn artists(all: Vec<Song>) -> Vec<Line> {
    let mut found: BTreeMap<String, (String, usize)> = BTreeMap::new();
    for s in &all {
        let name = filed_under(s);
        found.entry(fold(name)).or_insert_with(|| (name.to_string(), 0)).1 += 1;
    }
    found.into_values().map(|(name, n)| Line::Artist(Artist { name, ..Artist::default() }, n)).collect()
}

/// An artist's songs by album, disc and track.
fn artist_songs(library: &Library, name: &str) -> anyhow::Result<Vec<Song>> {
    let name = fold(name);
    let mut all = library.songs(SongSort::Album, 0, usize::MAX)?;
    all.retain(|s| fold(filed_under(s)) == name);
    Ok(all)
}

fn songs(songs: Vec<Song>) -> Vec<Line> {
    songs.into_iter().map(|s| Line::Song(Arc::new(s))).collect()
}

fn arcs(songs: Vec<Song>) -> Vec<Arc<Song>> {
    songs.into_iter().map(Arc::new).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use farfromthetree_library::LibrarySource;
    use std::cell::RefCell;

    struct Fake;
    impl LibrarySource for Fake {
        fn songs(&self, _: &mut dyn FnMut(usize, Option<usize>)) -> anyhow::Result<Vec<Song>> {
            Ok((0..300)
                .map(|i| Song {
                    library_id: Some(format!("i.{i}")),
                    catalog_id: Some(i.to_string()),
                    name: format!("Song {i:03}"),
                    artist: if i % 2 == 0 { "Beyonc\u{e9}" } else { "BEYONCE" }.into(),
                    album_artist: (i < 100).then(|| "Zed".into()),
                    ..Song::default()
                })
                .collect())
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
            let mut library = farfromthetree_library::open_in_memory()?;
            library.sync(&Fake, &mut |_| {})?;
            Ok(library)
        };
        run(open, rx, |a| got.borrow_mut().push(a));
        got.into_inner()
    }

    fn show(generation: u64, view: View) -> Ask {
        Ask::Show { generation, view }
    }

    fn name(l: &Line) -> &str {
        match l {
            Line::Song(s) => &s.name,
            Line::Artist(a, _) => &a.name,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn artists_are_listed_once_and_open_their_songs() {
        let got = answers(vec![show(1, View::Artists)]);
        let [Answer::Shown { count: 2, first, .. }] = &got[..] else { panic!("{got:?}") };
        assert!(matches!(&first[..], [Line::Artist(_, 200), Line::Artist(_, 100)]), "{first:?}");
        let got = answers(vec![show(1, View::Artist("beyonce".into()))]);
        assert!(matches!(&got[..], [Answer::Shown { count: 200, .. }]), "{got:?}");
    }

    #[test]
    fn forgetting_empties_the_library_and_the_sidebar() {
        let songs = |generation| show(generation, View::Songs(SongSort::Name));
        let got = answers(vec![Ask::Forget, songs(1)]);
        let [Answer::Playlists(lists), Answer::Shown { count: 0, first, .. }] = &got[..] else { panic!("{got:?}") };
        assert!(lists.is_empty() && first.is_empty());
    }

    #[test]
    fn a_mixed_list_plays_only_its_songs_and_opens_the_rest() {
        let song = |n: &str| Line::Song(Arc::new(Song { name: n.into(), ..Song::default() }));
        let album = Line::Album(Album { catalog_id: Some("9".into()), name: "Al".into(), artist: "Ar".into(), ..Album::default() });
        let lines = vec![Line::Heading("Songs".into()), song("a"), song("b"), Line::Heading("Albums".into()), album, song("c")];
        let ask = |index| vec![Ask::Hold { generation: 1, view: View::Online("q".into()), lines: lines.clone() }, Ask::Open { index }];
        let got = answers(ask(5));
        let [_, Answer::Play(_), Answer::Around { songs, index: 2 }] = &got[..] else { panic!("{got:?}") };
        assert_eq!(songs.len(), 3);
        let got = answers(ask(4));
        assert!(matches!(&got[..], [_, Answer::Open { view: View::OnlineAlbum(id), title }] if id == "9" && title == "Al - Ar"), "{got:?}");
        assert_eq!(answers(ask(0)).len(), 1, "a heading does nothing");
    }

    #[test]
    fn names_lead_to_apple_music_and_an_uploads_to_the_library() {
        let known = Song { catalog_id: Some("7".into()), artist: "A & B".into(), album: "Al".into(), ..Song::default() };
        let (view, title) = song_link(&known, Link::Artist).unwrap();
        assert_eq!((&view, title.as_str()), (&View::SongArtist("7".into(), "A & B".into()), "A & B"));
        assert_eq!(view.in_library(), Some(View::Artist("A & B".into())), "for when Apple Music has no such page");
        let (view, title) = song_link(&known, Link::Album).unwrap();
        let filed = Album { name: "Al".into(), artist: "A & B".into(), ..Album::default() };
        assert_eq!((&view, title.as_str()), (&View::SongAlbum("7".into(), filed.clone()), "Al - A & B"));
        assert_eq!(view.in_library(), Some(View::Album(filed)));
        assert_eq!(View::OnlineAlbum("9".into()).in_library(), None);
        let upload = Song { catalog_id: None, album_artist: Some("A".into()), ..known };
        assert_eq!(song_link(&upload, Link::Artist), Some((View::Artist("A".into()), "A".into())));
        let album = Album { name: "Al".into(), artist: "A".into(), ..Album::default() };
        assert_eq!(song_link(&upload, Link::Album), Some((View::Album(album.clone()), "Al - A".into())));
        assert_eq!(song_link(&Song::default(), Link::Artist), None);
        assert_eq!(song_link(&Song::default(), Link::Album), None);
        assert_eq!(Line::Album(album.clone()).link(Link::Artist), Some((View::NamedArtist("A".into()), "A".into())));
        let online = Album { catalog_id: Some("9".into()), ..album };
        assert_eq!(Line::Album(online.clone()).link(Link::Artist), Some((View::AlbumArtist("9".into()), "A".into())));
        assert_eq!(View::Album(online).whole(), Some(View::OnlineAlbum("9".into())));
    }

    #[test]
    fn following_a_name_opens_it() {
        let got = answers(vec![show(1, View::Search("song 299".into())), Ask::Follow { index: 0, to: Link::Artist }]);
        assert!(matches!(&got[..], [_, Answer::Open { view: View::SongArtist(id, _), .. }] if id == "299"), "{got:?}");
    }

    #[test]
    fn a_view_answers_with_its_size_and_first_page_then_pages() {
        let got = answers(vec![show(1, View::Songs(SongSort::Name)), Ask::Page { generation: 1, page: 2 }]);
        let [Answer::Shown { generation: 1, count: 300, first }, Answer::Page { page: 2, lines, .. }] = &got[..] else { panic!("{got:?}") };
        assert_eq!((first.len(), name(&first[0])), (PAGE, "Song 000"));
        assert_eq!((lines.len(), name(&lines[0])), (300 - 2 * PAGE, "Song 256"));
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
        let got = answers(vec![show(1, View::Search("song 29".into())), Ask::Open { index: 3 }]);
        let [Answer::Shown { count: 10, .. }, Answer::Play(song), Answer::Around { songs, index: 3 }] = &got[..] else { panic!("{got:?}") };
        assert_eq!(songs.len(), 10);
        assert_eq!(songs[3], *song);
        // A row that is gone by now plays nothing.
        assert_eq!(answers(vec![show(1, View::Search("song 29".into())), Ask::Open { index: 99 }]).len(), 1);
    }
}
