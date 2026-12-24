//! Farfromthetree: the window. It draws and forwards; the library is read on [`worker`]'s thread, songs
//! play in the engine process, and a sync and the sign-in window run on threads of their own.
#![cfg_attr(all(not(test), not(debug_assertions)), windows_subsystem = "windows")]

mod access;
mod catalog;
mod home;
mod lyrics;
mod player;
mod plugins;
mod rows;
mod settings;
mod sync;
mod text;
#[cfg(test)]
mod ui_tests;
mod worker;

slint::include_modules!();

use anyhow::{Context, Result};
use farfromthetree_apple::LyricLine;
use farfromthetree_library::SongSort;
use farfromthetree_player::engine::{EngineLink, ProcessEngine};
use farfromthetree_player::media_keys::{self, MediaKey, MediaKeys, Shown, Status};
use farfromthetree_player::outputs::{self, Output};
use farfromthetree_player::queue::Repeat;
use farfromthetree_plugins::{Now, Track};
use farfromthetree_protocol::NO_CONNECTION;
use player::{Player, State};
use settings::Settings;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use worker::{song_link, Answer, Ask, Line, Link, View};

const SORTS: [SongSort; 4] = [SongSort::Name, SongSort::Artist, SongSort::Album, SongSort::DateAdded];
const ACCENTS: [(&str, &str); 6] =
    [("Orange", "#ff7a45"), ("Pink", "#ff4d6d"), ("Violet", "#b388ff"), ("Blue", "#4da3ff"), ("Green", "#3ddc97"), ("White", "#ededed")];
/// Songs the queue panel lists; the rest are only counted.
const QUEUE_SHOWN: usize = 200;
/// How long Home stays as it is before it is asked for again.
const HOME_FRESH: std::time::Duration = std::time::Duration::from_secs(60 * 60);
const ASKING: &str = "Asking Apple Music...";

thread_local! {
    /// The app, for what other threads hand to the UI thread.
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

/// Runs `f` with the app on the UI thread, from any thread; nothing once the window is gone.
fn on_ui(f: impl FnOnce(&App) + Send + 'static) {
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(app) = APP.with(|a| a.borrow().clone()) {
            f(&app);
        }
    });
}

/// Something opened, and where its list was left.
#[derive(Clone)]
struct Place {
    view: View,
    title: String,
    selected: i32,
    scroll: f32,
}

impl Place {
    fn new(view: View, title: String) -> Place {
        Place { view, title, selected: 0, scroll: 0.0 }
    }
}

struct App {
    ui: Main,
    rows: Rc<rows::Rows>,
    player: RefCell<Player<ProcessEngine>>,
    settings: RefCell<Settings>,
    asks: Sender<Ask>,
    generation: Cell<u64>,
    /// What was opened, one inside the other, each with its title. The first is the sidebar's.
    places: RefCell<Vec<Place>>,
    /// Going back: the selected row and the scroll of the list about to be shown.
    back_to: Cell<Option<(i32, f32)>>,
    /// Why the library's part is shown and not Apple Music's page.
    instead: RefCell<Option<String>>,
    home: RefCell<home::Home>,
    /// When Home was last asked for; None when it has to be.
    home_asked: Cell<Option<std::time::Instant>>,
    covers: Rc<home::Covers>,
    /// The address of the cover in the sidebar.
    now_cover: RefCell<Option<String>>,
    catalog: Arc<catalog::Catalog>,
    outputs: RefCell<Vec<Output>>,
    /// The queue as the panel last showed it.
    queue_version: Cell<Option<u64>>,
    /// Started with the first song.
    keys: RefCell<Option<Option<MediaKeys>>>,
    query: RefCell<String>,
    plugins: plugins::Plugins,
    /// The play the plugins last heard of, and its song as they see it.
    told: RefCell<(u64, Option<Arc<Track>>)>,
    /// The song the lyrics panel is for, and its lyrics.
    lyrics: RefCell<(Option<String>, Vec<LyricLine>)>,
    clock: std::time::Instant,
    busy: Cell<bool>,
    /// Set by signing out: stops the sync that runs.
    stop_sync: RefCell<Arc<AtomicBool>>,
    started: Cell<Option<std::time::Instant>>,
}

fn main() -> Result<()> {
    // Slint's own menus follow the black theme; Windows' are white. This is its only switch.
    // SAFETY: nothing else runs yet, so no other thread can be reading the environment.
    unsafe { std::env::set_var("SLINT_NO_MUDA", "1") };
    // FARFROMTHETREE_TIMING prints when the list is ready, for the speed measurements.
    let started = std::env::var_os("FARFROMTHETREE_TIMING").map(|_| std::time::Instant::now());
    let saved = settings::load(&settings::path());
    text::follow_windows();
    let ui = Main::new()?;
    let asks = worker::spawn(|answer| on_ui(move |app| app.answer(answer)));
    let mut engine = ProcessEngine::new()?;
    engine.set_waker(Arc::new(|| on_ui(App::engine_spoke)));
    let mut player = Player::new(engine);
    player.set_volume(saved.volume);
    player.set_output(saved.output.clone());

    let rows = Rc::new(rows::Rows::new(asks.clone()));
    let catalog = Arc::<catalog::Catalog>::default();
    let (want, wanted) = std::sync::mpsc::channel();
    home::fetch_covers(&catalog, wanted);
    ui.set_cover_shown(saved.cover);
    ui.set_rows(ModelRc::from(rows.clone()));
    ui.set_volume(saved.volume as f32);
    ui.global::<Theme>().set_strong(saved.contrast.unwrap_or_else(access::windows_contrast));
    if let Some(accent) = colour(&saved.accent) {
        ui.global::<Theme>().set_accent(accent);
    }
    let app = Rc::new(App {
        ui: ui.clone_strong(),
        rows,
        player: RefCell::new(player),
        settings: RefCell::new(saved),
        asks,
        generation: Cell::new(0),
        places: RefCell::new(vec![Place::new(View::Home, String::new())]),
        back_to: Cell::new(None),
        instead: RefCell::default(),
        home: RefCell::default(),
        home_asked: Cell::new(None),
        covers: Rc::new(home::Covers::new(want)),
        now_cover: RefCell::new(None),
        catalog,
        outputs: RefCell::default(),
        queue_version: Cell::new(None),
        keys: RefCell::new(None),
        query: RefCell::default(),
        plugins: plugins::Plugins::default(),
        told: RefCell::default(),
        lyrics: RefCell::default(),
        clock: std::time::Instant::now(),
        busy: Cell::new(false),
        stop_sync: RefCell::default(),
        started: Cell::new(started),
    });
    APP.with(|a| *a.borrow_mut() = Some(app.clone()));
    connect(&ui, &app);
    ui.set_view_id("home".into());
    ui.set_accents(ModelRc::new(VecModel::from(
        ACCENTS.iter().filter_map(|(name, hex)| Some(Accent { name: (*name).into(), ink: colour(hex)? })).collect::<Vec<_>>(),
    )));
    let signed_out = !farfromthetree_apple::user_token_file().exists();
    app.ui.set_signed_out(signed_out);
    let (own_key, own_app) = plugins::Plugins::needs_own();
    ui.set_lastfm_own_key(own_key);
    ui.set_discord_own_app(own_app);
    ui.set_plugins(ModelRc::new(VecModel::from(vec![PluginState::default(); 3])));
    plugins::Plugins::resume(app.settings.borrow().discord);
    app.show();
    // Again when signed out: the program may have been closed before it was done emptying.
    let from_env = std::env::var_os("FARFROMTHETREE_USER_TOKEN").is_some();
    let _ = app.asks.send(if signed_out && !from_env { Ask::Forget } else { Ask::Reload });
    app.refresh();
    // Once the window is there: only then is its monitor known.
    slint::Timer::single_shot(std::time::Duration::ZERO, || on_ui(App::resize));
    ui.run()?;
    // Lets go of the engine, which ends its process.
    APP.with(|a| a.borrow_mut().take());
    let settings = app.settings.borrow().clone();
    settings::save(&settings::path(), &settings)
}

fn colour(hex: &str) -> Option<slint::Color> {
    settings::rgb(hex).map(|(r, g, b)| slint::Color::from_rgb_u8(r, g, b))
}

fn connect(ui: &Main, app: &Rc<App>) {
    // Weak: the window must not keep the app, which holds the window.
    macro_rules! on {
        ($set:ident, |$app:ident $(, $arg:ident)*| $body:expr) => {{
            let weak = Rc::downgrade(app);
            ui.$set(move |$($arg),*| {
                if let Some($app) = weak.upgrade() {
                    $body;
                }
            });
        }};
    }
    on!(on_show, |app, id| {
        let view = match id.as_str() {
            "home" => {
                // Pressed on Home itself: new picks.
                if app.ui.get_home() {
                    app.home_asked.set(None);
                }
                View::Home
            }
            "songs" => View::Songs(SongSort::Name),
            "albums" => View::Albums,
            "artists" => View::Artists,
            id => View::Playlist(id.to_string()),
        };
        *app.places.borrow_mut() = vec![Place::new(view, String::new())];
        app.ui.set_view_id(id);
        app.show();
    });
    on!(on_search, |app, text| {
        *app.query.borrow_mut() = text.trim().to_string();
        app.places.borrow_mut().truncate(1);
        app.show();
    });
    on!(on_sort_by, |app, by| {
        app.ui.set_sort(by);
        app.show();
    });
    on!(on_play, |app, i| {
        let _ = app.asks.send(Ask::Open { index: i.max(0) as usize });
    });
    on!(on_enqueue, |app, i, next| {
        let _ = app.asks.send(Ask::Enqueue { index: i.max(0) as usize, next });
    });
    on!(on_back, |app| {
        if app.places.borrow().len() > 1 {
            app.places.borrow_mut().pop();
            app.back_to.set(app.places.borrow().last().map(|p| (p.selected, p.scroll)));
            app.show();
        }
    });
    on!(on_open_card, |app, shelf, card| app.open_card(shelf as usize, card as usize));
    on!(on_card_artist, |app, shelf, card| {
        let link = app.home.borrow().shelf(shelf as usize).get(card as usize).and_then(|l| l.link(Link::Artist));
        app.go(link);
    });
    on!(on_follow, |app, i, artist| {
        let _ = app.asks.send(Ask::Follow { index: i.max(0) as usize, to: if artist { Link::Artist } else { Link::Album } });
    });
    on!(on_follow_now, |app, artist| {
        let link = app.player.borrow().current().and_then(|s| song_link(s, if artist { Link::Artist } else { Link::Album }));
        app.go(link);
    });
    on!(on_queue_artist, |app, i| {
        let link = app.player.borrow().song(i as usize).and_then(|s| song_link(s, Link::Artist));
        app.go(link);
    });
    on!(on_whole, |app| {
        let link = app.places.borrow().last().and_then(|p| Some((p.view.whole()?, p.title.clone())));
        app.go(link);
    });
    on!(on_show_cover, |app, on| {
        app.settings.borrow_mut().cover = on;
        app.ui.set_cover_shown(on);
        app.refresh();
        app.save();
    });
    on!(on_search_online, |app, text| {
        let text = text.trim().to_string();
        if !text.is_empty() {
            app.places.borrow_mut().truncate(1);
            app.open(View::Online(text.clone()), format!("Apple Music: {text}"));
        }
    });
    on!(on_queue_jump, |app, i| app.act(|p| p.jump(i as usize)));
    on!(on_queue_remove, |app, i| app.act(|p| p.remove(i as usize)));
    on!(on_open_panel, |app, panel| match panel {
        1 | 2 => app.refresh(),
        3 => app.list_outputs(),
        _ => {}
    });
    on!(on_choose_output, |app, i| {
        let id = (i as usize).checked_sub(1).and_then(|i| app.outputs.borrow().get(i).map(|o| o.id.clone()));
        app.settings.borrow_mut().output = id.clone();
        app.ui.set_output(i);
        app.act(|p| p.set_output(id));
        app.save();
    });
    on!(on_choose_size, |app, by| {
        let size = match by {
            0 => None,
            by => Some(access::step(app.size(), by > 0)),
        };
        app.settings.borrow_mut().size = size;
        app.resize();
        app.save();
    });
    on!(on_rescaled, |app| app.resize());
    on!(on_choose_contrast, |app, on| {
        app.settings.borrow_mut().contrast = Some(on);
        app.ui.global::<Theme>().set_strong(on);
        app.save();
    });
    on!(on_choose_accent, |app, c| {
        app.settings.borrow_mut().accent = format!("#{:02x}{:02x}{:02x}", c.red(), c.green(), c.blue());
        app.ui.global::<Theme>().set_accent(c);
        app.save();
    });
    on!(on_switch_plugin, |app, id, typed, secret| app.plugins.switch(&app, id, typed.into(), secret.into()));
    on!(on_seek_line, |app, i| {
        let start = app.lyrics.borrow().1.get(i as usize).and_then(|l| l.start_ms);
        if let Some(ms) = start {
            app.act(|p| p.seek(f64::from(ms) / 1000.0));
        }
    });
    on!(on_sign_out, |app| {
        app.act(Player::clear);
        app.catalog.forget();
        match farfromthetree_apple::forget_user_token() {
            Ok(()) => app.signed_out(),
            Err(e) => app.ui.set_status(format!("Signing out failed: {e:#}").into()),
        }
    });
    on!(on_toggle, |app| app.act(Player::toggle));
    on!(on_next, |app| app.act(Player::next));
    on!(on_previous, |app| app.act(Player::previous));
    on!(on_seek, |app, at| app.act(|p| p.seek(f64::from(at) * p.duration())));
    on!(on_toggle_shuffle, |app| app.act(Player::toggle_shuffle));
    on!(on_cycle_repeat, |app| app.act(Player::cycle_repeat));
    on!(on_set_volume, |app, v| {
        app.settings.borrow_mut().volume = f64::from(v);
        app.ui.set_volume(v);
        app.act(|p| p.set_volume(f64::from(v)));
    });
    on!(on_sync, |app| app.sync());
    on!(on_sign_in, |app| app.sign_in());
}

impl App {
    fn act(&self, f: impl FnOnce(&mut Player<ProcessEngine>)) {
        f(&mut self.player.borrow_mut());
        self.refresh();
    }

    /// How large everything is drawn, in percent.
    fn size(&self) -> u16 {
        self.settings.borrow().size.unwrap_or_else(access::windows_size)
    }

    /// Draws the window at the chosen size: after a choice, and when Windows changed the scale
    /// under it, as when it moves to another monitor.
    fn resize(&self) {
        let size = self.size();
        self.ui.set_size(i32::from(size));
        self.ui.set_own_size(self.settings.borrow().size.is_some());
        if access::resize(self.ui.window(), size) {
            self.home.borrow().resize(self.pixels(self.ui.get_cover_size()));
            self.refresh();
        }
    }

    fn open(&self, view: View, title: String) {
        {
            let mut places = self.places.borrow_mut();
            if let Some(here) = places.last_mut() {
                // The same name again leads nowhere new.
                if here.view == view {
                    return;
                }
                (here.selected, here.scroll) = (self.ui.get_selected(), self.ui.get_scroll());
            }
            places.push(Place::new(view, title));
        }
        self.show();
    }

    fn go(&self, link: Option<(View, String)>) {
        if let Some((view, title)) = link {
            self.open(view, title);
        }
    }

    /// Opens a card of Home. A song plays, with the shelf's other songs after it.
    fn open_card(&self, shelf: usize, card: usize) {
        let (link, songs) = {
            let home = self.home.borrow();
            let lines = home.shelf(shelf);
            let songs: Vec<_> = lines.iter().map(|l| if let Line::Song(s) = l { Some(s.clone()) } else { None }).collect();
            (lines.get(card).and_then(Line::opens), songs)
        };
        if let Some(Some(song)) = songs.get(card).cloned() {
            let at = songs[..card].iter().flatten().count();
            self.act(|p| {
                p.play(song);
                p.surround(songs.into_iter().flatten().collect(), at);
            });
        } else {
            self.go(link);
        }
    }

    /// Shows Home, and asks Apple for it when there is none or it is old.
    fn show_home(&self) {
        if self.ui.get_signed_out() || self.home_asked.get().is_some_and(|t| t.elapsed() < HOME_FRESH) {
            return;
        }
        let asked = std::time::Instant::now();
        self.home_asked.set(Some(asked));
        self.set_home(Vec::new());
        self.ui.set_empty_note(ASKING.into());
        let catalog = self.catalog.clone();
        std::thread::spawn(move || {
            let found = catalog.home();
            on_ui(move |app| {
                // Asked for again meanwhile, or signed out.
                if app.home_asked.get() != Some(asked) {
                    return;
                }
                let note = match found {
                    Ok(shelves) => {
                        app.set_home(shelves);
                        "Apple Music has no picks for you yet".to_string()
                    }
                    Err(e) => {
                        app.home_asked.set(None);
                        format!("{}\nPress Home to try again", app.failed("Home did not load", &e))
                    }
                };
                if app.ui.get_home() {
                    app.ui.set_empty_note(note.into());
                }
            });
        });
    }

    fn set_home(&self, shelves: Vec<catalog::Shelf>) {
        // At the size they are drawn: the renderer does not smooth what it shrinks.
        let (home, shown) = home::Home::new(shelves, self.pixels(self.ui.get_cover_size()), &self.covers);
        *self.home.borrow_mut() = home;
        self.ui.set_shelves(shown);
        self.ui.invoke_home_top();
    }

    fn pixels(&self, length: f32) -> u32 {
        (length * self.ui.window().scale_factor()).round() as u32
    }

    fn got_cover(&self, url: &str, pixels: Option<home::Pixels>) {
        self.covers.put(url, pixels);
        self.home.borrow().arrived(url);
        if self.now_cover.borrow().as_deref() == Some(url) {
            self.draw_cover(url);
        }
    }

    fn draw_cover(&self, url: &str) {
        let image = self.covers.get(url);
        self.ui.set_has_cover(image.is_some());
        self.ui.set_now_cover(image.unwrap_or_default());
    }

    /// Puts the playing song's cover in the sidebar, unless it is there or hidden.
    fn show_now_cover(&self, artwork: Option<&str>) {
        let artwork = artwork.filter(|_| self.ui.get_cover_shown());
        let url = artwork.map(|a| farfromthetree_apple::artwork_url(a, self.pixels(200.0)));
        if *self.now_cover.borrow() == url {
            return;
        }
        self.now_cover.borrow_mut().clone_from(&url);
        match url {
            Some(url) => self.draw_cover(&url),
            None => {
                self.ui.set_has_cover(false);
                self.ui.set_now_cover(slint::Image::default());
            }
        }
    }

    /// Lists nothing, and says why.
    fn list_nothing(&self, generation: u64, note: &str) {
        self.rows.reset(generation, 0, Vec::new());
        self.ui.set_count(0);
        self.ui.set_empty_note(note.into());
    }

    /// Lists what the sidebar, the filter, the sort and what was opened say.
    fn show(&self) {
        let Place { view, title, .. } = self.places.borrow().last().cloned().expect("the sidebar's place always stays");
        let back_to = self.back_to.take();
        self.instead.take();
        if !self.busy.get() {
            self.ui.set_status("".into());
        }
        let query = self.query.borrow().clone();
        let top = self.places.borrow().len() == 1;
        let view = match view {
            View::Albums if !query.is_empty() => View::SearchAlbums(query),
            View::Artists if !query.is_empty() => View::SearchArtists(query),
            _ if top && !query.is_empty() => View::Search(query),
            View::Songs(_) => View::Songs(SORTS[self.ui.get_sort().clamp(0, 3) as usize]),
            view => view,
        };
        self.ui.set_place(title.into());
        self.ui.set_sortable(matches!(view, View::Songs(_)));
        self.ui.set_partial(view.whole().is_some());
        let was_home = self.ui.get_home();
        self.ui.set_home(view == View::Home);
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        if view == View::Home {
            if self.home_asked.get().is_some() {
                self.ui.set_empty_note(ASKING.into());
            }
            self.show_home();
            return;
        }
        self.back_to.set(back_to);
        if !view.is_online() {
            if was_home {
                // Not the list from before Home, for the moment until this one is here.
                self.list_nothing(generation, "");
            }
            let _ = self.asks.send(Ask::Show { generation, view });
            return;
        }
        if let Some(found) = self.catalog.kept(&view) {
            self.found(generation, view, found);
            return;
        }
        self.list_nothing(generation, ASKING);
        let catalog = self.catalog.clone();
        std::thread::spawn(move || {
            let found = catalog.fetch(&view);
            on_ui(move |app| {
                // Something else was opened meanwhile.
                if app.generation.get() != generation {
                    return;
                }
                match found {
                    Ok(found) => app.found(generation, view, found),
                    Err(e) => {
                        let why = app.failed("This did not open", &e);
                        app.ui.set_empty_note(why.as_str().into());
                        if let Some(local) = view.in_library() {
                            if let Some(here) = app.places.borrow_mut().last_mut() {
                                here.view = local;
                            }
                            app.show();
                            *app.instead.borrow_mut() = Some(why);
                        }
                    }
                }
            });
        });
    }

    fn found(&self, generation: u64, view: View, found: catalog::Found) {
        if let Some(title) = found.title {
            self.ui.set_place(title.as_str().into());
            if let Some(here) = self.places.borrow_mut().last_mut() {
                here.title = title;
            }
        }
        let _ = self.asks.send(Ask::Hold { generation, view, lines: found.lines });
    }

    /// Says what went wrong, and asks for a sign-in when Apple no longer accepts this one.
    fn failed(&self, what: &str, e: &anyhow::Error) -> String {
        let why = format!("{e:#}");
        if why.contains("HTTP 401") || why.contains("HTTP 403") {
            self.refused();
            self.catalog.forget();
        }
        let why = if farfromthetree_apple::offline(e) { NO_CONNECTION.to_string() } else { format!("{what}: {why}") };
        self.ui.set_status(why.as_str().into());
        why
    }

    fn answer(&self, answer: Answer) {
        match answer {
            Answer::Shown { generation, count, first } if generation == self.generation.get() => {
                self.rows.reset(generation, count, first);
                self.ui.set_count(count as i32);
                let instead = self.instead.take();
                let nothing = if self.query.borrow().is_empty() { "Nothing here yet" } else { "Nothing matches" };
                self.ui.set_empty_note(instead.as_deref().unwrap_or(if self.busy.get() { "" } else { nothing }).into());
                match self.back_to.take() {
                    Some((selected, scroll)) => self.ui.invoke_go_to(selected, scroll),
                    None => self.ui.invoke_to_top(),
                }
                if let Some(t) = self.started.take() {
                    eprintln!("list ready after {} ms", t.elapsed().as_millis());
                }
            }
            Answer::Empty if !self.ui.get_signed_out() => self.first_sync(),
            Answer::Empty => {}
            Answer::Shown { .. } => {}
            Answer::Page { generation, page, lines } => self.rows.page(generation, page, lines),
            Answer::Open { view, title } => self.open(view, title),
            Answer::Enqueue { songs, next } => self.act(|p| p.enqueue(songs, next)),
            Answer::Play(song) => self.act(|p| p.play(song)),
            Answer::Around { songs, index } => self.act(|p| p.surround(songs, index)),
            Answer::Playlists(lists) => {
                let lists: Vec<_> = lists.into_iter().map(|(id, name)| Playlist { id: id.into(), name: name.into() }).collect();
                self.ui.set_playlists(ModelRc::new(VecModel::from(lists)));
            }
            Answer::Failed(why) => self.ui.set_status(why.into()),
        }
    }

    fn engine_spoke(&self) {
        let (any, sign_in) = {
            let mut p = self.player.borrow_mut();
            (p.poll(), p.take_sign_in())
        };
        if any {
            self.refresh();
        }
        if sign_in {
            self.refused();
        }
    }

    /// Apple no longer accepts the sign-in: asks for a new one, and keeps the library.
    fn refused(&self) {
        if !self.ui.get_signed_out() {
            self.ui.set_expired(true);
            self.ui.set_signed_out(true);
        }
    }

    /// Signed out on purpose: nothing of the library stays on this PC.
    fn signed_out(&self) {
        self.stop_sync.borrow().store(true, Ordering::SeqCst);
        self.ui.set_expired(false);
        self.ui.set_signed_out(true);
        self.ui.set_status(if self.busy.get() { "Stopping the sync..." } else { "" }.into());
        let _ = self.asks.send(Ask::Forget);
        *self.places.borrow_mut() = vec![Place::new(View::Home, String::new())];
        self.ui.set_view_id("home".into());
        self.forget_home();
        self.show();
    }

    /// What was picked for one account is not shown to another.
    fn forget_home(&self) {
        self.home_asked.set(None);
        self.set_home(Vec::new());
        self.covers.clear();
    }

    /// Puts the player's state on screen. Slint redraws only what changed.
    fn refresh(&self) {
        let p = self.player.borrow();
        let ui = &self.ui;
        let (title, artist, id) = match p.current() {
            Some(s) => (s.name.as_str(), s.artist.as_str(), s.catalog_id.as_deref().unwrap_or_default()),
            None => ("", "", ""),
        };
        self.show_now_cover(p.current().and_then(|s| s.artwork.as_deref()));
        ui.set_now_title(title.into());
        ui.set_now_artist(artist.into());
        ui.set_notice(p.message().into());
        ui.set_now_id(id.into());
        ui.set_playing(matches!(p.state(), State::Playing | State::Loading));
        let (position, duration) = (p.position(), p.duration());
        ui.set_progress(if duration > 0.0 { (position / duration) as f32 } else { 0.0 });
        ui.set_elapsed(if title.is_empty() { String::new() } else { rows::clock(position) }.into());
        ui.set_total(if title.is_empty() { String::new() } else { rows::clock(duration) }.into());
        ui.set_shuffle(p.shuffle());
        ui.set_repeat(match p.repeat() {
            Repeat::Off => 0,
            Repeat::All => 1,
            Repeat::One => 2,
        });
        if ui.get_panel() == 1 && self.queue_version.replace(Some(p.version())) != Some(p.version()) {
            let next: Vec<_> = p
                .upcoming(QUEUE_SHOWN)
                .map(|(i, s)| Queued { index: i as i32, title: s.name.as_str().into(), artist: s.artist.as_str().into() })
                .collect();
            ui.set_queue_left(p.left() as i32);
            ui.set_queue(ModelRc::new(VecModel::from(next)));
        }
        self.tell_plugins(&p);
        if ui.get_panel() == 2 {
            self.show_lyrics(id, position);
        }
        let shown = p.current().map(|s| Shown {
            title: s.name.clone(),
            artist: s.artist.clone(),
            album: s.album.clone(),
            status: match p.state() {
                State::Playing | State::Loading => Status::Playing,
                State::Paused => Status::Paused,
                State::Stopped => Status::Stopped,
            },
            position,
            duration,
        });
        let mut keys = self.keys.borrow_mut();
        if shown.is_some() && keys.is_none() {
            let pressed = Arc::new(|key| on_ui(move |app| app.media_key(key)));
            let started = media_keys::start(pressed, |why| eprintln!("media keys are off: {why}"));
            *keys = Some(started.inspect_err(|e| eprintln!("media keys are off: {e:#}")).ok());
        }
        if let Some(Some(keys)) = &*keys {
            keys.update(shown.as_ref());
        }
    }

    /// Puts the lyrics of song `id` in the panel, fetching them when it is a new one.
    fn show_lyrics(&self, id: &str, position: f64) {
        if self.lyrics.borrow().0.as_deref() != Some(id) {
            *self.lyrics.borrow_mut() = (Some(id.to_string()), Vec::new());
            self.ui.set_lyrics(ModelRc::default());
            self.ui.set_lyric(-1);
            self.ui.set_lyrics_note(if id.is_empty() { "Nothing plays" } else { "Looking for the lyrics..." }.into());
            if !id.is_empty() {
                let (id, catalog) = (id.to_string(), self.catalog.clone());
                std::thread::spawn(move || {
                    let found = catalog.client().and_then(|c| c.lyrics(&id));
                    on_ui(move |app| app.got_lyrics(id, found));
                });
            }
        }
        let line = lyrics::line_at(&self.lyrics.borrow().1, position);
        self.ui.set_lyric(line.map_or(-1, |i| i as i32));
    }

    fn got_lyrics(&self, id: String, found: Result<Vec<LyricLine>>) {
        if self.lyrics.borrow().0.as_deref() != Some(id.as_str()) {
            return;
        }
        let lines = match found {
            Ok(lines) => {
                self.ui.set_lyrics_note(if lines.is_empty() { "Apple Music has no lyrics for this song" } else { "" }.into());
                lines
            }
            Err(e) => {
                self.ui.set_lyrics_note(if farfromthetree_apple::offline(&e) {
                    NO_CONNECTION.into()
                } else {
                    format!("No lyrics: {e:#}").into()
                });
                Vec::new()
            }
        };
        self.ui.set_lyrics_timed(lines.iter().any(|l| l.start_ms.is_some()));
        let texts: Vec<slint::SharedString> = lines.iter().map(|l| l.text.as_str().into()).collect();
        self.ui.set_lyrics(ModelRc::new(VecModel::from(texts)));
        *self.lyrics.borrow_mut() = (Some(id), lines);
        self.refresh();
    }

    fn tell_plugins(&self, p: &Player<ProcessEngine>) {
        if !self.plugins.any() {
            return;
        }
        let mut told = self.told.borrow_mut();
        if p.current().is_none() || told.1.is_none() || told.0 != p.plays() {
            let track = p.current().map(|s| Track {
                title: s.name.clone(),
                artist: s.artist.clone(),
                album: s.album.clone(),
                album_artist: s.album_artist.clone(),
                duration: f64::from(s.duration_ms) / 1000.0,
            });
            *told = (p.plays(), track.map(Arc::new));
        }
        self.plugins.update(&Now {
            track: told.1.clone().filter(|_| p.state() != State::Stopped),
            play: p.plays(),
            playing: p.state() == State::Playing,
            position: p.position(),
            at: self.clock.elapsed().as_secs_f64(),
            unix: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()),
        });
    }

    fn plugin_status(&self, id: plugins::Id, on: bool, status: &str) {
        self.ui.get_plugins().set_row_data(id as usize, PluginState { on, status: status.into() });
        if id == plugins::Id::Discord && self.settings.borrow().discord != on {
            self.settings.borrow_mut().discord = on;
            self.save();
        }
    }

    fn media_key(&self, key: MediaKey) {
        let state = self.player.borrow().state();
        let playing = matches!(state, State::Playing | State::Loading);
        match key {
            MediaKey::Next => self.act(Player::next),
            MediaKey::Previous => self.act(Player::previous),
            MediaKey::Play if !playing => self.act(Player::toggle),
            MediaKey::Pause | MediaKey::Stop if playing => self.act(Player::toggle),
            _ => {}
        }
    }

    /// Asks Windows, off this thread, which outputs there are.
    fn list_outputs(&self) {
        std::thread::spawn(|| {
            let found = outputs::list().unwrap_or_default();
            on_ui(move |app| {
                let chosen = app.settings.borrow().output.clone();
                let mut names: Vec<slint::SharedString> = vec!["System default".into()];
                names.extend(found.iter().map(|o| o.name.as_str().into()));
                let mut at = chosen.as_ref().map_or(0, |id| found.iter().position(|o| o.id == *id).map_or(names.len(), |i| i + 1));
                if at == names.len() && chosen.is_some() {
                    // Playback uses the default meanwhile; choosing this row again changes nothing.
                    names.push("Your chosen output (not connected)".into());
                } else {
                    at = at.min(names.len() - 1);
                }
                app.ui.set_outputs(ModelRc::new(VecModel::from(names)));
                app.ui.set_output(at as i32);
                *app.outputs.borrow_mut() = found;
            });
        });
    }

    fn set_busy(&self, busy: bool, status: &str) {
        self.busy.set(busy);
        self.ui.set_busy(busy);
        self.ui.set_status(status.into());
    }

    /// Fills an empty library, once: an account with no songs is not asked again and again.
    fn first_sync(&self) {
        thread_local!(static TRIED: Cell<bool> = const { Cell::new(false) });
        if !TRIED.with(|t| t.replace(true)) {
            self.sync();
        }
    }

    fn sync(&self) {
        if self.busy.get() {
            return;
        }
        self.set_busy(true, "Syncing...");
        let stop = Arc::new(AtomicBool::new(false));
        *self.stop_sync.borrow_mut() = stop.clone();
        std::thread::spawn(move || {
            let result = sync_library(&stop);
            on_ui(move |app| match result {
                Ok(None) => app.set_busy(false, ""),
                // Signed out before it began.
                Err(_) if stop.load(Ordering::SeqCst) => app.set_busy(false, ""),
                Ok(Some(songs)) => {
                    let _ = app.asks.send(Ask::Reload);
                    app.set_busy(false, "");
                    app.show();
                    app.ui.set_status(format!("{songs} songs").into());
                }
                Err(e) => {
                    app.set_busy(false, "");
                    app.failed("Sync failed", &e);
                }
            });
        });
    }

    fn sign_in(&self) {
        if self.busy.get() {
            return;
        }
        self.set_busy(true, "Waiting for the sign-in...");
        std::thread::spawn(|| {
            let done = std::env::current_exe()
                .map(|exe| exe.with_file_name("farfromthetree-signin.exe"))
                .and_then(|exe| std::process::Command::new(exe).status());
            on_ui(move |app| match done.map(|s| s.code()) {
                Ok(Some(0)) => {
                    app.set_busy(false, "");
                    app.ui.set_expired(false);
                    app.ui.set_signed_out(false);
                    app.catalog.forget();
                    app.forget_home();
                    app.sync();
                    app.show();
                }
                Ok(Some(2)) => app.set_busy(false, ""),
                Ok(_) => app.set_busy(false, "The sign-in did not work"),
                Err(e) => app.set_busy(false, &format!("The sign-in window did not open: {e}")),
            });
        });
    }

    /// Saves in the background; closing the window saves once more, and waits.
    fn save(&self) {
        let settings = self.settings.borrow().clone();
        std::thread::spawn(move || {
            if let Err(e) = settings::save(&settings::path(), &settings) {
                eprintln!("saving the settings failed: {e:#}");
            }
        });
    }
}

fn sync_library(stop: &AtomicBool) -> Result<Option<usize>> {
    let client = farfromthetree_apple::Client::new()?;
    let mut library = farfromthetree_library::open(&farfromthetree_library::default_path()).context("opening the library")?;
    let mut last = std::time::Instant::now();
    sync::run(&mut library, &client, stop, &mut |p| {
        if last.elapsed().as_millis() > 200 {
            last = std::time::Instant::now();
            on_ui(move |app| {
                let total = p.total.map(|t| format!(" of {t}")).unwrap_or_default();
                app.ui.set_status(format!("Syncing {}: {}{total}", p.stage, p.done).into());
            });
        }
    })
}
