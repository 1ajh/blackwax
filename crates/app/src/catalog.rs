//! Apple Music's side of the list: searches and pages from the catalogue. Each takes a request or
//! two, so they run on threads of their own and never hold up the library.

use crate::worker::{Line, View};
use anyhow::Result;
use farfromthetree_apple::browse::{Item, Page};
use farfromthetree_apple::Client;
use std::sync::{Arc, Mutex};

/// Results of each kind per search.
const LIMIT: u32 = 25;

#[derive(Default)]
pub struct Catalog {
    client: Mutex<Option<Client>>,
}

impl Catalog {
    /// The client, set up on first use and kept.
    pub fn client(&self) -> Result<Client> {
        let mut slot = self.client.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            *slot = Some(Client::new()?);
        }
        Ok(slot.clone().expect("just set"))
    }

    /// After signing in or out: the next use sets up a new one.
    pub fn forget(&self) {
        *self.client.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub fn fetch(&self, view: &View) -> Result<Vec<Line>> {
        let client = self.client()?;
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
            View::OnlineAlbum(id) => {
                let (_, songs, extras) = client.album_page(id)?;
                let mut lines: Vec<Line> = songs.into_iter().map(|s| Line::Song(Arc::new(s))).collect();
                shelves(&mut lines, extras);
                lines
            }
            View::OnlineArtist(id) => {
                let mut lines = Vec::new();
                shelves(&mut lines, client.artist_page(id)?);
                lines
            }
            View::OnlinePlaylist(id) => client.catalog_playlist_tracks(id)?.into_iter().map(|s| Line::Song(Arc::new(s))).collect(),
            _ => Vec::new(),
        })
    }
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
