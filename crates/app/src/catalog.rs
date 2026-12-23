//! Apple Music's side of the list: searches and pages from the catalogue. Each takes a request or
//! two, so they run on threads of their own and never hold up the library.

use crate::worker::{Line, View};
use anyhow::{Context, Result};
use farfromthetree_apple::browse::{Item, Page};
use farfromthetree_apple::search::with_top_picks;
use farfromthetree_apple::Client;
use farfromthetree_library::{fold, Artist};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};

/// Results of each kind per search.
const LIMIT: u32 = 25;

/// Pages kept, so that going back is instant.
const KEEP: usize = 16;

/// What a page lists, and its title where that was not known before.
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub title: Option<String>,
    pub lines: Vec<Line>,
}

/// A titled row of Home.
pub type Shelf = (String, Vec<Line>);

#[derive(Default)]
pub struct Catalog {
    client: Mutex<Option<Client>>,
    /// The newest last.
    pages: Mutex<VecDeque<(View, Found)>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Catalog {
    /// The client, set up on first use and kept.
    pub fn client(&self) -> Result<Client> {
        let mut slot = lock(&self.client);
        if slot.is_none() {
            *slot = Some(Client::new()?);
        }
        Ok(slot.clone().expect("just set"))
    }

    /// After signing in or out: the next use sets up a new one.
    pub fn forget(&self) {
        *lock(&self.client) = None;
        lock(&self.pages).clear();
    }

    /// A page fetched before, if it is still here.
    pub fn kept(&self, view: &View) -> Option<Found> {
        lock(&self.pages).iter().find(|(v, _)| v == view).map(|(_, found)| found.clone())
    }

    fn keep(&self, view: &View, found: &Found) {
        let mut pages = lock(&self.pages);
        pages.retain(|(v, _)| v != view);
        if pages.len() >= KEEP {
            pages.pop_front();
        }
        pages.push_back((view.clone(), found.clone()));
    }

    /// Home's shelves. Two sets of requests, side by side.
    pub fn home(&self) -> Result<Vec<Shelf>> {
        let client = self.client()?;
        let (picks, home) = std::thread::scope(|s| {
            let picks = s.spawn(|| client.top_picks());
            let home = client.home_page();
            (picks.join().unwrap_or(Ok(None)), home)
        });
        Ok(home_shelves(with_top_picks(home, picks)?))
    }

    pub fn fetch(&self, view: &View) -> Result<Found> {
        let client = self.client()?;
        let artist = |found: Option<Artist>| {
            let id = found.and_then(|a| a.catalog_id).context("Apple Music has no page for this artist")?;
            let page = client.artist_page(&id)?;
            let mut lines = Vec::new();
            let title = Some(page.title.clone()).filter(|t| !t.is_empty());
            shelves(&mut lines, page);
            anyhow::Ok(Found { title, lines })
        };
        let found = match view {
            View::OnlineArtist(id) => artist(Some(Artist { catalog_id: Some(id.clone()), ..Artist::default() }))?,
            View::SongArtist(song, _) => artist(client.song_artists(song)?.into_iter().next())?,
            View::AlbumArtist(album) => artist(client.album_artists(album)?.into_iter().next())?,
            View::NamedArtist(name) => artist(client.search_all(name, LIMIT)?.artists.into_iter().find(|a| fold(&a.name) == fold(name)))?,
            View::SongAlbum(song, _) => {
                let id = client.song_albums(song)?.into_iter().find_map(|a| a.catalog_id);
                album(&client, &id.context("Apple Music has no page for this album")?)?
            }
            view => Found { title: None, lines: self.lines(&client, view)? },
        };
        self.keep(view, &found);
        Ok(found)
    }

    fn lines(&self, client: &Client, view: &View) -> Result<Vec<Line>> {
        Ok(match view {
            View::Online(query) => {
                let found = client.search_all(query, LIMIT)?;
                let mut lines = Vec::new();
                section(&mut lines, "Songs", found.songs.into_iter().map(|s| Line::Song(Arc::new(s))));
                section(&mut lines, "Albums", found.albums.into_iter().map(Line::Album));
                section(&mut lines, "Artists", found.artists.into_iter().map(|a| Line::Artist(a, 0)));
                section(&mut lines, "Playlists", found.playlists.into_iter().map(Line::Playlist));
                lines
            }
            View::OnlineAlbum(id) => album(client, id)?.lines,
            View::OnlinePlaylist(id) => client.catalog_playlist_tracks(id)?.into_iter().map(|s| Line::Song(Arc::new(s))).collect(),
            _ => Vec::new(),
        })
    }
}

fn album(client: &Client, id: &str) -> Result<Found> {
    let (album, songs, extras) = client.album_page(id)?;
    let mut lines: Vec<Line> = songs.into_iter().map(|s| Line::Song(Arc::new(s))).collect();
    shelves(&mut lines, extras);
    Ok(Found { title: Line::Album(album).opens().map(|(_, title)| title), lines })
}

/// The shelves with something on them this player can open.
fn home_shelves(page: Page) -> Vec<Shelf> {
    let shelves = page.shelves.into_iter().map(|s| (s.title, s.items.into_iter().filter_map(line).collect::<Vec<_>>()));
    shelves.filter(|(_, lines)| !lines.is_empty()).collect()
}

fn shelves(lines: &mut Vec<Line>, page: Page) {
    for shelf in page.shelves {
        section(lines, &shelf.title, shelf.items.into_iter().filter_map(line));
    }
}

/// What the list can show of a shelf; stations, radio shows and categories it cannot play.
fn line(item: Item) -> Option<Line> {
    Some(match item {
        Item::Song(s) => Line::Song(Arc::new(s)),
        Item::Album(a) => Line::Album(a),
        Item::Artist(a) => Line::Artist(a, 0),
        Item::Playlist(p) => Line::Playlist(p),
        Item::Station(_) | Item::Category(_) | Item::Show(_) => return None,
    })
}

/// A heading and its lines, or nothing when there are none.
fn section(lines: &mut Vec<Line>, title: &str, items: impl Iterator<Item = Line>) {
    let mut items = items.peekable();
    if items.peek().is_some() {
        lines.push(Line::Heading(title.to_string()));
        lines.extend(items);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use farfromthetree_apple::browse::{Shelf, Station};
    use farfromthetree_library::Song;

    #[test]
    fn home_leaves_out_what_cannot_be_opened() {
        let page = Page {
            shelves: vec![
                Shelf { title: "Mixed".into(), items: vec![Item::Station(Station::default()), Item::Song(Song::default())] },
                Shelf { title: "Stations for You".into(), items: vec![Item::Station(Station::default())] },
            ],
            ..Page::default()
        };
        let home = home_shelves(page);
        assert!(matches!(&home[..], [(title, lines)] if title == "Mixed" && lines.len() == 1), "{home:?}");
    }

    #[test]
    fn the_latest_pages_are_kept_until_the_account_changes() {
        let catalog = Catalog::default();
        let view = |i: usize| View::OnlineAlbum(i.to_string());
        for i in 0..=KEEP {
            catalog.keep(&view(i), &Found { title: Some(i.to_string()), lines: Vec::new() });
        }
        assert!(catalog.kept(&view(0)).is_none());
        assert_eq!(catalog.kept(&view(KEEP)).unwrap().title, Some(KEEP.to_string()));
        catalog.forget();
        assert!(catalog.kept(&view(KEEP)).is_none());
    }

    #[test]
    fn shelves_become_headed_sections_without_empty_ones() {
        let page = Page {
            shelves: vec![
                Shelf { title: "Top Songs".into(), items: vec![Item::Song(Song::default()), Item::Station(Station::default())] },
                Shelf { title: "Stations".into(), items: vec![Item::Station(Station::default())] },
            ],
            ..Page::default()
        };
        let mut lines = Vec::new();
        shelves(&mut lines, page);
        assert!(matches!(&lines[..], [Line::Heading(h), Line::Song(_)] if h == "Top Songs"), "{lines:?}");
    }
}
