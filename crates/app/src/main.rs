//! Blackwax: the window. It draws and forwards; the library is read on [`worker`]'s thread, songs
//! play in the engine process, and a sync and the sign-in window run on threads of their own.
#![cfg_attr(all(not(test), not(debug_assertions)), windows_subsystem = "windows")]

mod player;
mod rows;
mod settings;
mod worker;

slint::include_modules!();

use anyhow::{Context, Result};
use blackwax_library::SongSort;
use blackwax_player::engine::{EngineLink, ProcessEngine};
use blackwax_player::queue::Repeat;
use player::{Player, State};
use settings::Settings;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use worker::{Answer, Ask, View};

const SORTS: [SongSort; 4] = [SongSort::Name, SongSort::Artist, SongSort::Album, SongSort::DateAdded];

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

struct App {
    ui: Main,
    rows: Rc<rows::Rows>,
    player: RefCell<Player<ProcessEngine>>,
    settings: RefCell<Settings>,
    asks: Sender<Ask>,
    generation: Cell<u64>,
    /// What is listed when nothing is typed: a playlist's id, or None for all songs.
    place: RefCell<Option<String>>,
    query: RefCell<String>,
    busy: Cell<bool>,
    started: Cell<Option<std::time::Instant>>,
}

fn main() -> Result<()> {
    // BLACKWAX_TIMING prints when the list is ready, for the speed measurements.
    let started = std::env::var_os("BLACKWAX_TIMING").map(|_| std::time::Instant::now());
    let saved = settings::load(&settings::path());
    let ui = Main::new()?;
    let asks = worker::spawn(|answer| on_ui(move |app| app.answer(answer)));
    let mut engine = ProcessEngine::new()?;
    engine.set_waker(Arc::new(|| on_ui(App::engine_spoke)));
    let mut player = Player::new(engine);
    player.set_volume(saved.volume);
    player.set_output(saved.output.clone());

    let rows = Rc::new(rows::Rows::new(asks.clone()));
    ui.set_rows(ModelRc::from(rows.clone()));
    ui.set_volume(saved.volume as f32);
    if let Some((r, g, b)) = settings::rgb(&saved.accent) {
        ui.global::<Theme>().set_accent(slint::Color::from_rgb_u8(r, g, b));
    }
    let app = Rc::new(App {
        ui: ui.clone_strong(),
        rows,
        player: RefCell::new(player),
        settings: RefCell::new(saved),
        asks,
        generation: Cell::new(0),
        place: RefCell::default(),
        query: RefCell::default(),
        busy: Cell::new(false),
        started: Cell::new(started),
    });
    APP.with(|a| *a.borrow_mut() = Some(app.clone()));
    connect(&ui, &app);
    app.ui.set_signed_out(!blackwax_apple::user_token_file().exists());
    app.show();
    let _ = app.asks.send(Ask::Reload);
    app.refresh();
    ui.run()?;
    // Lets go of the engine, which ends its process.
    APP.with(|a| a.borrow_mut().take());
    app.save();
    Ok(())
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
        *app.place.borrow_mut() = (!id.is_empty()).then(|| id.to_string());
        app.show();
    });
    on!(on_search, |app, text| {
        *app.query.borrow_mut() = text.trim().to_string();
        app.show();
    });
    on!(on_sort_by, |app, by| {
        app.ui.set_sort(by);
        app.show();
    });
    on!(on_play, |app, i| {
        let _ = app.asks.send(Ask::Play { index: i.max(0) as usize });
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

    /// Lists what the sidebar, the filter and the sort say.
    fn show(&self) {
        let place = self.place.borrow().clone();
        let query = self.query.borrow().clone();
        self.ui.set_view_id(place.as_deref().unwrap_or_default().into());
        let view = match place {
            _ if !query.is_empty() => View::Search(query),
            Some(id) => View::Playlist(id),
            None => View::Songs(SORTS[self.ui.get_sort().clamp(0, 3) as usize]),
        };
        self.generation.set(self.generation.get() + 1);
        let _ = self.asks.send(Ask::Show { generation: self.generation.get(), view });
    }

    fn answer(&self, answer: Answer) {
        match answer {
            Answer::Shown { generation, count, first } if generation == self.generation.get() => {
                self.rows.reset(generation, count, first);
                self.ui.set_count(count as i32);
                self.ui.invoke_to_top();
                if let Some(t) = self.started.take() {
                    eprintln!("list ready after {} ms", t.elapsed().as_millis());
                }
                if count == 0 && self.query.borrow().is_empty() && self.place.borrow().is_none() && !self.ui.get_signed_out() {
                    self.first_sync();
                }
            }
            Answer::Shown { .. } => {}
            Answer::Page { generation, page, songs } => self.rows.page(generation, page, songs),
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
            self.ui.set_signed_out(true);
        }
    }

    /// Puts the player's state on screen. Slint redraws only what changed.
    fn refresh(&self) {
        let p = self.player.borrow();
        let ui = &self.ui;
        let (title, artist, id) = match p.current() {
            Some(s) => (s.name.as_str(), s.artist.as_str(), s.catalog_id.as_deref().unwrap_or_default()),
            None => ("", "", ""),
        };
        ui.set_now_title(title.into());
        ui.set_now_artist(if p.message().is_empty() { artist } else { p.message() }.into());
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
        std::thread::spawn(|| {
            let result = sync_library();
            on_ui(move |app| match result {
                Ok(songs) => {
                    app.set_busy(false, &format!("{songs} songs"));
                    let _ = app.asks.send(Ask::Reload);
                    app.show();
                }
                Err(e) => {
                    let why = format!("{e:#}");
                    // Apple's answer to a sign-in that has expired or was revoked.
                    if why.contains("HTTP 401") || why.contains("HTTP 403") {
                        app.ui.set_signed_out(true);
                    }
                    app.set_busy(false, &format!("Sync failed: {why}"));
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
                .map(|exe| exe.with_file_name("blackwax-signin.exe"))
                .and_then(|exe| std::process::Command::new(exe).status());
            on_ui(move |app| match done.map(|s| s.code()) {
                Ok(Some(0)) => {
                    app.set_busy(false, "");
                    app.ui.set_signed_out(false);
                    app.sync();
                }
                Ok(Some(2)) => app.set_busy(false, ""),
                Ok(_) => app.set_busy(false, "The sign-in did not work"),
                Err(e) => app.set_busy(false, &format!("The sign-in window did not open: {e}")),
            });
        });
    }

    fn save(&self) {
        if let Err(e) = settings::save(&settings::path(), &self.settings.borrow()) {
            eprintln!("saving the settings failed: {e:#}");
        }
    }
}

fn sync_library() -> Result<usize> {
    let client = blackwax_apple::Client::new()?;
    let mut library = blackwax_library::open(&blackwax_library::default_path()).context("opening the library")?;
    let mut last = std::time::Instant::now();
    let stats = library.sync(&client, &mut |p| {
        if last.elapsed().as_millis() > 200 {
            last = std::time::Instant::now();
            on_ui(move |app| {
                let total = p.total.map(|t| format!(" of {t}")).unwrap_or_default();
                app.ui.set_status(format!("Syncing {}: {}{total}", p.stage, p.done).into());
            });
        }
    })?;
    Ok(stats.songs)
}
