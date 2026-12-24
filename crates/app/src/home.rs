//! Home: shelves of covers, and the covers themselves. A cover is fetched when it first comes on
//! screen, by threads of its own, and only so many are kept.

use crate::catalog::{Catalog, Shelf};
use crate::worker::Line;
use crate::{on_ui, Card};
use anyhow::Result;
use slint::{Image, Model, ModelNotify, ModelRc, ModelTracker, Rgb8Pixel, SharedPixelBuffer, VecModel};
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

/// Covers kept: more than a large screen shows.
const KEEP: usize = 160;
/// Covers fetched at once.
const FETCHERS: usize = 6;

pub type Pixels = SharedPixelBuffer<Rgb8Pixel>;

pub struct Covers {
    wanted: Sender<String>,
    /// By address, with when it was last looked at. No image: asked for.
    have: RefCell<HashMap<String, (u64, Option<Image>)>>,
    clock: Cell<u64>,
}

impl Covers {
    /// `wanted` hears of each cover that is not here.
    pub fn new(wanted: Sender<String>) -> Covers {
        Covers { wanted, have: RefCell::default(), clock: Cell::new(0) }
    }

    fn tick(&self) -> u64 {
        self.clock.set(self.clock.get() + 1);
        self.clock.get()
    }

    /// The cover, or None and it is fetched.
    pub fn get(&self, url: &str) -> Option<Image> {
        let now = self.tick();
        let mut have = self.have.borrow_mut();
        if let Some((seen, image)) = have.get_mut(url) {
            *seen = now;
            return image.clone();
        }
        if have.len() >= KEEP {
            if let Some(oldest) = have.iter().min_by_key(|(_, (seen, _))| *seen).map(|(url, _)| url.clone()) {
                have.remove(&oldest);
            }
        }
        have.insert(url.to_string(), (now, None));
        let _ = self.wanted.send(url.to_string());
        None
    }

    /// A cover came, or did not: then the next look asks again.
    pub fn put(&self, url: &str, pixels: Option<Pixels>) {
        let now = self.tick();
        let mut have = self.have.borrow_mut();
        match pixels {
            Some(p) => have.insert(url.to_string(), (now, Some(Image::from_rgb8(p)))),
            None => have.remove(url),
        };
    }

    pub fn clear(&self) {
        self.have.borrow_mut().clear();
    }
}

/// Fetches what `wanted` names and hands it to the app.
pub fn fetch_covers(catalog: &Arc<Catalog>, wanted: Receiver<String>) {
    let wanted = Arc::new(Mutex::new(wanted));
    for _ in 0..FETCHERS {
        let (wanted, catalog) = (wanted.clone(), catalog.clone());
        std::thread::spawn(move || loop {
            let next = wanted.lock().unwrap_or_else(|e| e.into_inner()).recv();
            let Ok(url) = next else { return };
            let got = catalog.client().and_then(|c| decode(&c.get_bytes(&url)?));
            on_ui(move |app| app.got_cover(&url, got.ok()));
        });
    }
}

fn decode(jpeg: &[u8]) -> Result<Pixels> {
    let image = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)?.into_rgb8();
    Ok(Pixels::clone_from_slice(image.as_raw(), image.width(), image.height()))
}

/// The cards of one shelf.
pub struct Cards {
    lines: Vec<Line>,
    /// Width of a cover in pixels of the screen.
    size: Cell<u32>,
    covers: Rc<Covers>,
    notify: ModelNotify,
}

fn artwork(line: &Line) -> Option<&str> {
    match line {
        Line::Song(s) => s.artwork.as_deref(),
        Line::Album(a) => a.artwork.as_deref(),
        Line::Artist(a, _) => a.artwork.as_deref(),
        Line::Playlist(p) => p.artwork.as_deref(),
        Line::Heading(_) => None,
    }
}

impl Cards {
    fn url(&self, line: &Line) -> Option<String> {
        artwork(line).map(|a| farfromthetree_apple::artwork_url(a, self.size.get()))
    }

    fn arrived(&self, url: &str) {
        for (i, line) in self.lines.iter().enumerate() {
            if self.url(line).as_deref() == Some(url) {
                self.notify.row_changed(i);
            }
        }
    }
}

impl Model for Cards {
    type Data = Card;

    fn row_count(&self) -> usize {
        self.lines.len()
    }

    fn row_data(&self, i: usize) -> Option<Card> {
        let line = self.lines.get(i)?;
        let (kind, title, subtitle) = match line {
            Line::Song(s) => (0, s.name.as_str(), s.artist.as_str()),
            Line::Album(a) => (1, a.name.as_str(), a.artist.as_str()),
            Line::Artist(a, _) => (2, a.name.as_str(), "Artist"),
            Line::Playlist(p) => (3, p.name.as_str(), p.curator.as_deref().unwrap_or("Playlist")),
            Line::Heading(h) => (4, h.as_str(), ""),
        };
        let cover = self.url(line).and_then(|url| self.covers.get(&url)).unwrap_or_default();
        Some(Card { kind, title: title.into(), subtitle: subtitle.into(), cover })
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// What Home shows.
#[derive(Default)]
pub struct Home {
    shelves: Vec<Rc<Cards>>,
}

impl Home {
    pub fn new(shelves: Vec<Shelf>, size: u32, covers: &Rc<Covers>) -> (Home, ModelRc<crate::Shelf>) {
        let mut home = Home::default();
        let mut shown = Vec::new();
        let mut before = 0;
        for (title, lines) in shelves {
            let count = lines.len() as i32;
            let cards = Rc::new(Cards { lines, size: Cell::new(size), covers: covers.clone(), notify: ModelNotify::default() });
            home.shelves.push(cards.clone());
            shown.push(crate::Shelf { title: title.into(), cards: ModelRc::from(cards), first: 0, before });
            before += count;
        }
        (home, ModelRc::new(VecModel::from(shown)))
    }

    /// The lines of a shelf.
    pub fn shelf(&self, i: usize) -> &[Line] {
        self.shelves.get(i).map_or(&[], |s| &s.lines)
    }

    /// The covers are drawn `size` pixels wide from now on.
    pub fn resize(&self, size: u32) {
        for shelf in &self.shelves {
            if shelf.size.replace(size) != size {
                (0..shelf.lines.len()).for_each(|i| shelf.notify.row_changed(i));
            }
        }
    }

    pub fn arrived(&self, url: &str) {
        self.shelves.iter().for_each(|s| s.arrived(url));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use farfromthetree_library::Album;

    fn album(n: usize) -> Line {
        Line::Album(Album { name: format!("a{n}"), artwork: Some(format!("https://x/{n}/{{w}}x{{h}}bb.jpg")), ..Album::default() })
    }

    #[test]
    fn a_cover_is_asked_for_once_when_its_card_is_looked_at() {
        let (tx, wanted) = std::sync::mpsc::channel();
        let covers = Rc::new(Covers::new(tx));
        let (home, shown) = Home::new(vec![("S".into(), vec![album(0), album(1)])], 156, &covers);
        assert_eq!(wanted.try_iter().count(), 0, "nothing is on screen yet");
        let cards = shown.row_data(0).unwrap().cards;
        cards.row_data(1);
        cards.row_data(1);
        let url = "https://x/1/156x156bb.jpg";
        assert_eq!(wanted.try_iter().collect::<Vec<_>>(), [url]);
        covers.put(url, Some(Pixels::new(4, 4)));
        home.arrived(url);
        assert_eq!(cards.row_data(1).unwrap().cover.size().width, 4);
        assert_eq!(wanted.try_iter().count(), 0);
    }

    #[test]
    fn covers_are_asked_for_again_at_a_new_size() {
        let (tx, wanted) = std::sync::mpsc::channel();
        let covers = Rc::new(Covers::new(tx));
        let (home, shown) = Home::new(vec![("S".into(), vec![album(0)])], 132, &covers);
        let cards = shown.row_data(0).unwrap().cards;
        cards.row_data(0);
        home.resize(264);
        cards.row_data(0);
        assert_eq!(wanted.try_iter().collect::<Vec<_>>(), ["https://x/0/132x132bb.jpg", "https://x/0/264x264bb.jpg"]);
    }

    #[test]
    fn shelves_know_how_many_cards_come_before_them() {
        let covers = Rc::new(Covers::new(std::sync::mpsc::channel().0));
        let (_, shown) =
            Home::new(vec![("A".into(), vec![album(0), album(1)]), ("B".into(), vec![album(2)]), ("C".into(), vec![])], 132, &covers);
        assert_eq!(shown.iter().map(|s| s.before).collect::<Vec<_>>(), [0, 2, 3]);
    }

    #[test]
    fn a_cover_that_failed_is_asked_for_again() {
        let (tx, wanted) = std::sync::mpsc::channel();
        let covers = Covers::new(tx);
        covers.get("u");
        covers.put("u", None);
        covers.get("u");
        assert_eq!(wanted.try_iter().count(), 2);
    }

    #[test]
    fn the_covers_looked_at_longest_ago_go_first() {
        let (tx, wanted) = std::sync::mpsc::channel();
        let covers = Covers::new(tx);
        (0..KEEP).for_each(|i| drop(covers.get(&i.to_string())));
        covers.get("0");
        covers.get("new");
        assert_eq!(covers.have.borrow().len(), KEEP);
        wanted.try_iter().for_each(drop);
        covers.get("0");
        assert_eq!(wanted.try_iter().count(), 0, "it was looked at again");
        covers.get("1");
        assert_eq!(wanted.try_iter().count(), 1);
    }

    #[test]
    fn what_is_not_a_picture_is_an_error() {
        assert!(decode(b"<html>").is_err());
    }
}
