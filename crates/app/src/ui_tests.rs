//! The window worked by keyboard alone. No window opens: Slint draws none and takes keys all the same.

use crate::{Accent, Card, Main, PluginState, Queued, Row, Shelf, Theme};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Key, Platform, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, Model, ModelRc, PhysicalSize, PlatformError, SharedString, VecModel};
use std::cell::RefCell;
use std::rc::Rc;

struct Nowhere(Rc<MinimalSoftwareWindow>);
impl Platform for Nowhere {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }
}

fn model<T: Clone + 'static>(items: impl IntoIterator<Item = T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items.into_iter().collect::<Vec<_>>()))
}

struct Bench {
    ui: Main,
    done: Rc<RefCell<Vec<String>>>,
}

impl Bench {
    /// The window at 1100 x 720 with three songs, two shelves, three playlists and a queue.
    fn new() -> Bench {
        // Each test has its own thread, and Slint a platform for each.
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Nowhere(window.clone()))).unwrap();
        let ui = Main::new().unwrap();
        ui.set_rows(model((0..3).map(|i| Row {
            id: format!("{i}").into(),
            title: format!("song {i}").into(),
            artist: "a".into(),
            album: "b".into(),
            ..Row::default()
        })));
        ui.set_count(3);
        ui.set_view_id("songs".into());
        ui.set_sortable(true);
        ui.set_playlists(model((0..3).map(|i| crate::Playlist { id: format!("p{i}").into(), name: format!("list {i}").into() })));
        let shelf = |n: i32, before| Shelf { title: "s".into(), cards: model((0..n).map(|_| Card::default())), first: 0, before };
        ui.set_shelves(model([shelf(9, 0), shelf(2, 9)]));
        ui.set_queue(model((0..3).map(|i| Queued { index: i + 5, title: "t".into(), artist: "a".into() })));
        ui.set_queue_left(3);
        ui.set_plugins(model(vec![PluginState::default(); 3]));
        ui.set_accents(model([Accent { name: "Blue".into(), ink: slint::Color::from_rgb_u8(0, 0, 255) }]));
        ui.set_volume(0.5);
        let done = Rc::new(RefCell::new(Vec::new()));
        macro_rules! note {
            ($($set:ident($($arg:ident),*) $name:literal;)*) => {$({
                let done = done.clone();
                ui.$set(move |$($arg),*| {
                    #[allow(unused_mut)]
                    let mut what = String::from($name);
                    $(what += &format!(" {}", $arg);)*
                    done.borrow_mut().push(what);
                });
            })*};
        }
        note! {
            on_show(id) "show"; on_play(i) "play"; on_follow(i, artist) "follow"; on_open_card(s, c) "card"; on_card_artist(s, c) "card artist";
            on_choose_size(by) "size"; on_choose_contrast(on) "contrast"; on_show_cover(on) "cover"; on_choose_accent(i) "accent"; on_set_volume(v) "volume"; on_toggle() "toggle"; on_next() "next";
            on_enqueue(i, next) "enqueue"; on_queue_jump(i) "jump"; on_queue_remove(i) "remove"; on_queue_artist(i) "queue artist"; on_back() "back"; on_sort_by(i) "sort";
            on_sync() "sync"; on_toggle_shuffle() "shuffle"; on_previous() "previous"; on_cycle_repeat() "repeat";
        }
        ui.show().unwrap();
        window.set_size(PhysicalSize::new(1100, 720));
        ui.window().dispatch_event(WindowEvent::WindowActiveChanged(true));
        Bench { ui, done }
    }

    fn key(&self, key: impl Into<SharedString>) {
        let text = key.into();
        self.ui.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        self.ui.window().dispatch_event(WindowEvent::KeyReleased { text });
        slint::platform::update_timers_and_animations();
    }

    fn with(&self, held: Key, key: impl Into<SharedString>) {
        self.ui.window().dispatch_event(WindowEvent::KeyPressed { text: held.into() });
        self.key(key);
        self.ui.window().dispatch_event(WindowEvent::KeyReleased { text: held.into() });
    }

    /// What was asked for since the last look.
    fn done(&self) -> Vec<String> {
        self.done.take()
    }
}

/// What Enter does at each stop of Tab. A window each, as some buttons move the focus or open a panel.
fn stops(prepare: fn(&Bench)) -> Vec<String> {
    let at = |stop: usize| {
        std::thread::spawn(move || {
            let b = Bench::new();
            prepare(&b);
            (0..stop).for_each(|_| b.key(Key::Tab));
            b.key(Key::Return);
            b.done()
        })
    };
    (0..40).flat_map(|stop| at(stop).join().unwrap()).collect()
}

#[test]
fn tab_reaches_every_control_and_enter_presses_it() {
    let done = stops(|_| ());
    for what in [
        "show home",
        "show songs",
        "show albums",
        "show artists",
        "show p0",
        "sync",
        "sort 0",
        "sort 1",
        "sort 2",
        "sort 3",
        "play 0",
        "shuffle",
        "previous",
        "toggle",
        "next",
        "repeat",
    ] {
        assert!(done.iter().any(|d| d == what), "nothing reaches \"{what}\": {done:?}");
    }
}

#[test]
fn tab_reaches_the_settings() {
    let done = stops(|b| {
        b.ui.set_panel(3);
        b.ui.set_size(100);
        b.ui.set_own_size(true);
    });
    for what in ["accent argb(255, 0, 0, 255)", "size 0", "size -1", "size 1", "contrast true", "cover true", "sync"] {
        assert!(done.iter().any(|d| d == what), "nothing reaches \"{what}\": {done:?}");
    }
}

#[test]
fn space_presses_the_control_with_the_focus_and_pauses_everywhere_else() {
    let b = Bench::new();
    b.key(" ");
    assert_eq!(b.done(), ["toggle"]);
    b.key(Key::Tab);
    b.key(Key::Tab);
    b.key(" ");
    assert_eq!(b.done(), ["previous"], "after the list come the player's buttons: shuffle, then this");
}

#[test]
fn the_list_is_one_stop_and_its_keys_are_the_arrows() {
    let b = Bench::new();
    b.key(Key::DownArrow);
    b.key(Key::Return);
    b.with(Key::Shift, Key::Return);
    assert_eq!(b.done(), ["play 1", "follow 1 true"]);
    b.key(Key::Tab);
    b.key(Key::Return);
    assert_eq!(b.done(), ["shuffle"], "Tab leaves the list, it does not go to the next row");
    b.with(Key::Shift, Key::Tab);
    b.key(Key::Return);
    assert_eq!(b.done(), ["play 1"], "and comes back to where it was");
}

#[test]
fn a_songs_menu_opens_at_its_first_choice_and_gives_the_keys_back() {
    let b = Bench::new();
    b.key(Key::DownArrow);
    b.key(Key::Menu);
    b.key(Key::DownArrow);
    b.key(Key::Return);
    b.with(Key::Shift, Key::F10);
    b.key(Key::UpArrow);
    b.key(Key::Return);
    assert_eq!(b.done(), ["enqueue 1 true", "follow 1 false"], "the second choice, and from the first up to the last");
    b.key(Key::Menu);
    b.key(Key::Escape);
    b.key(Key::DownArrow);
    b.key(Key::Return);
    assert_eq!(b.done(), ["play 2"]);
}

#[test]
fn the_playlists_are_one_stop_too() {
    let b = Bench::new();
    // Back from the list over the four columns, the filter, sync and the cover's button.
    (0..8).for_each(|_| b.with(Key::Shift, Key::Tab));
    b.key(Key::DownArrow);
    b.key(Key::DownArrow);
    b.key(Key::DownArrow);
    b.key(Key::Return);
    assert_eq!(b.done(), ["show p2"]);
}

#[test]
fn homes_covers_open_and_lead_to_their_artist() {
    let b = Bench::new();
    b.ui.set_home(true);
    b.key(Key::DownArrow);
    b.key(Key::DownArrow);
    b.key(Key::RightArrow);
    b.key(Key::Return);
    b.with(Key::Shift, Key::Return);
    assert_eq!(b.done(), ["card 1 1", "card artist 1 1"]);
}

#[test]
fn the_queue_is_worked_from_the_keyboard() {
    let b = Bench::new();
    b.key("q");
    b.key(Key::Tab);
    b.key(Key::DownArrow);
    b.key(Key::Return);
    b.key(Key::DownArrow);
    b.key(Key::Delete);
    b.with(Key::Shift, Key::Return);
    assert_eq!(b.done(), ["jump 6", "remove 6", "queue artist 6"], "a jump goes back to the top of what is next");
    b.key(Key::Escape);
    b.key(Key::Return);
    assert_eq!(b.done(), ["play 0"], "closing the panel gives the list its keys back");
}

#[test]
fn size_and_volume_have_keys_that_work_anywhere() {
    let b = Bench::new();
    b.key(Key::Tab);
    for key in ["+", "=", "-", "0"] {
        b.with(Key::Control, key);
    }
    b.with(Key::Control, Key::UpArrow);
    b.with(Key::Control, Key::DownArrow);
    assert_eq!(b.done(), ["size 1", "size 1", "size -1", "size 0", "volume 0.55", "volume 0.45"]);
}

#[test]
fn the_filter_keeps_its_letters() {
    let b = Bench::new();
    b.key("/");
    b.key("q");
    b.key(" ");
    b.key("-");
    assert_eq!(b.done(), [""; 0]);
    b.with(Key::Control, "+");
    assert_eq!(b.done(), ["size 1"], "the size changes while typing, too");
    b.key(Key::Escape);
    b.key(Key::Return);
    assert_eq!(b.done(), ["play 0"]);
}

#[test]
fn the_sidebar_makes_room_for_a_panel_in_a_narrow_window() {
    fn narrow(b: &Bench) {
        let window = b.ui.window();
        window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1.5 });
        window.dispatch_event(WindowEvent::Resized { size: slint::LogicalSize::new(733.0, 480.0) });
    }
    let home = |done: Vec<String>| done.iter().any(|d| d == "show home");
    assert!(home(stops(narrow)));
    assert!(!home(stops(|b| {
        narrow(b);
        b.key("q");
    })));
}

#[test]
fn the_volume_is_all_there_in_the_smallest_window() {
    let b = Bench::new();
    let window = b.ui.window();
    window.dispatch_event(WindowEvent::Resized { size: slint::LogicalSize::new(640.0, 400.0) });
    let position = slint::LogicalPosition::new(640.0 - 18.0, 400.0 - 34.0);
    let button = slint::platform::PointerEventButton::Left;
    window.dispatch_event(WindowEvent::PointerPressed { position, button });
    window.dispatch_event(WindowEvent::PointerReleased { position, button });
    let volume: f32 = b.done().last().and_then(|d| d.strip_prefix("volume ")?.parse().ok()).expect("the slider ends there");
    assert!(volume > 0.9, "{volume}");
}

/// WCAG's contrast between two colours.
fn contrast(a: slint::Color, b: slint::Color) -> f64 {
    let light = |c: slint::Color| {
        let part = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * part(c.red()) + 0.7152 * part(c.green()) + 0.0722 * part(c.blue()) + 0.05
    };
    let (a, b) = (light(a), light(b));
    a.max(b) / a.min(b)
}

#[test]
fn text_and_controls_stand_out_from_what_is_behind_them() {
    let b = Bench::new();
    let t = b.ui.global::<Theme>();
    let black = slint::Color::from_rgb_u8(0, 0, 0);
    let accents: Vec<_> = crate::ACCENTS.iter().map(|(_, hex)| crate::colour(hex).unwrap()).collect();
    for strong in [false, true] {
        t.set_strong(strong);
        let least = if strong { 7.0 } else { 4.5 };
        for behind in [black, t.get_hover(), t.get_selected()] {
            for ink in [t.get_text(), t.get_dim()] {
                assert!(contrast(ink, behind) >= least, "{ink:?} on {behind:?}: {}", contrast(ink, behind));
            }
            for ink in &accents {
                assert!(contrast(*ink, behind) >= 4.5, "{ink:?} on {behind:?}: {}", contrast(*ink, behind));
            }
        }
        assert!(contrast(t.get_faint(), black) >= least);
        assert!(contrast(t.get_edge(), black) >= 3.0);
    }
    assert_eq!(b.ui.get_accents().row_count(), 1);
}
