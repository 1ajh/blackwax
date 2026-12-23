//! The list's rows, fetched a page at a time as they come on screen. A row not here yet is blank
//! until its page arrives.

use crate::worker::{Ask, PAGE};
use crate::Row;
use blackwax_library::Song;
use slint::{Model, ModelNotify, ModelTracker};
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::mpsc::Sender;

/// Pages kept: enough for any screen and the way back, whatever the library's size.
const KEEP: usize = 48;

pub struct Rows {
    generation: Cell<u64>,
    count: Cell<usize>,
    /// None: asked for.
    pages: RefCell<HashMap<usize, Option<Vec<Row>>>>,
    asks: Sender<Ask>,
    notify: ModelNotify,
}

impl Rows {
    pub fn new(asks: Sender<Ask>) -> Rows {
        Rows { generation: Cell::new(0), count: Cell::new(0), pages: RefCell::default(), asks, notify: ModelNotify::default() }
    }

    /// Lists something else.
    pub fn reset(&self, generation: u64, count: usize, first: Vec<Song>) {
        self.generation.set(generation);
        self.count.set(count);
        *self.pages.borrow_mut() = HashMap::from([(0, Some(first.iter().map(row).collect()))]);
        self.notify.reset();
    }

    pub fn page(&self, generation: u64, page: usize, songs: Vec<Song>) {
        if generation != self.generation.get() {
            return;
        }
        let n = songs.len();
        {
            let mut pages = self.pages.borrow_mut();
            if pages.len() >= KEEP {
                if let Some(far) = pages.keys().copied().max_by_key(|p| p.abs_diff(page)) {
                    pages.remove(&far);
                }
            }
            pages.insert(page, Some(songs.iter().map(row).collect()));
        }
        (page * PAGE..page * PAGE + n).for_each(|i| self.notify.row_changed(i));
    }
}

impl Model for Rows {
    type Data = Row;

    fn row_count(&self) -> usize {
        self.count.get()
    }

    fn row_data(&self, i: usize) -> Option<Row> {
        if i >= self.count.get() {
            return None;
        }
        let page = i / PAGE;
        let mut pages = self.pages.borrow_mut();
        if let Some(have) = pages.get(&page) {
            return Some(have.as_ref().and_then(|rows| rows.get(i % PAGE).cloned()).unwrap_or_default());
        }
        pages.insert(page, None);
        let _ = self.asks.send(Ask::Page { generation: self.generation.get(), page });
        Some(Row::default())
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn row(s: &Song) -> Row {
    Row {
        id: s.catalog_id.as_deref().unwrap_or_default().into(),
        title: s.name.as_str().into(),
        artist: s.artist.as_str().into(),
        album: s.album.as_str().into(),
        time: clock(f64::from(s.duration_ms) / 1000.0).into(),
        explicit: s.explicit,
    }
}

/// Seconds as `m:ss` or `h:mm:ss`.
pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(i: usize) -> Song {
        Song { name: format!("s{i}"), ..Song::default() }
    }

    #[test]
    fn rows_are_asked_for_once_and_old_answers_are_dropped() {
        let (tx, rx) = std::sync::mpsc::channel();
        let rows = Rows::new(tx);
        rows.reset(1, 1000, (0..PAGE).map(song).collect());
        assert_eq!(rows.row_data(5).unwrap().title, "s5");
        assert_eq!(rows.row_data(PAGE).unwrap(), Row::default());
        rows.row_data(PAGE + 1);
        assert_eq!(rx.try_iter().count(), 1);
        rows.page(0, 1, vec![song(7)]);
        assert_eq!(rows.row_data(PAGE).unwrap(), Row::default());
        rows.page(1, 1, (PAGE..2 * PAGE).map(song).collect());
        assert_eq!(rows.row_data(PAGE).unwrap().title.as_str(), format!("s{PAGE}"));
        assert!(rows.row_data(1000).is_none());
    }

    #[test]
    fn a_long_scroll_keeps_a_bounded_number_of_pages() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let rows = Rows::new(tx);
        rows.reset(1, 1_000_000, Vec::new());
        for p in 1..500 {
            rows.row_data(p * PAGE);
            rows.page(1, p, vec![song(p)]);
        }
        assert!(rows.pages.borrow().len() <= KEEP + 1);
        assert_eq!(rows.row_data(499 * PAGE).unwrap().title, "s499");
    }

    #[test]
    fn times_read_as_a_clock() {
        assert_eq!([clock(0.0), clock(61.9), clock(3725.0), clock(-1.0)], ["0:00", "1:01", "1:02:05", "0:00"]);
    }
}
