//! What the play buttons do: the queue, the engine and what the bar shows. No interface code, so
//! all of it is tested against a recording engine.

use farfromthetree_library::Song;
use farfromthetree_player::engine::EngineLink;
use farfromthetree_player::queue::{Queue, Repeat};
use farfromthetree_player::rng::Rng;
use farfromthetree_protocol::{needs_sign_in, Command, Event, NO_CONNECTION};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Stopped,
    Loading,
    Playing,
    Paused,
}

/// Previous goes back to the song's start once this many seconds have played.
const RESTART_AFTER: f64 = 3.0;
/// Songs in a row that may fail before playback stops trying the next one.
const MAX_FAILURES: u32 = 3;
/// Songs prepared ahead, so a skip starts at once.
const PREFETCH: usize = 2;

pub struct Player<E> {
    engine: E,
    queue: Queue,
    rng: Rng,
    state: State,
    position: f64,
    duration: f64,
    /// The engine process is up, as far as its events have said.
    engine_up: bool,
    /// The engine went away under a playing song and was started again; cleared once it plays.
    restarted: bool,
    failures: u32,
    /// The connection went away under the current song: the engine no longer holds it, so carrying
    /// on means starting it again from its place.
    lost: bool,
    message: String,
    sign_in: bool,
    /// Counts changes to the queue, so the panel is rebuilt only then.
    version: u64,
    /// Counts songs started from their beginning.
    plays: u64,
}

impl<E: EngineLink> Player<E> {
    pub fn new(engine: E) -> Self {
        Player {
            engine,
            queue: Queue::default(),
            rng: Rng::from_clock(),
            state: State::Stopped,
            position: 0.0,
            duration: 0.0,
            engine_up: false,
            restarted: false,
            failures: 0,
            lost: false,
            message: String::new(),
            sign_in: false,
            version: 0,
            plays: 0,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }
    pub fn position(&self) -> f64 {
        self.position
    }
    pub fn duration(&self) -> f64 {
        self.duration
    }
    pub fn message(&self) -> &str {
        &self.message
    }
    pub fn current(&self) -> Option<&Song> {
        self.queue.current()
    }
    pub fn shuffle(&self) -> bool {
        self.queue.shuffle()
    }
    pub fn repeat(&self) -> Repeat {
        self.queue.repeat()
    }
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn plays(&self) -> u64 {
        self.plays
    }

    /// The next `n` songs with their places in the queue.
    pub fn upcoming(&self, n: usize) -> impl Iterator<Item = (usize, &Song)> {
        let from = self.queue.pos().map_or(0, |p| p + 1);
        self.queue.entries().iter().enumerate().skip(from).take(n).map(|(i, e)| (i, &*e.song))
    }

    /// The queue's song `index`.
    pub fn song(&self, index: usize) -> Option<&Song> {
        self.queue.entries().get(index).map(|e| &*e.song)
    }

    /// How many songs come after this one.
    pub fn left(&self) -> usize {
        self.queue.len() - self.queue.pos().map_or(0, |p| p + 1)
    }

    /// Plays the queue's song `index`.
    pub fn jump(&mut self, index: usize) {
        self.failures = 0;
        if self.queue.jump(index) {
            self.start(0.0);
        }
    }

    pub fn remove(&mut self, index: usize) {
        if self.queue.remove(index) {
            self.version += 1;
            self.prefetch();
        }
    }

    /// Queues songs after this one or after everything; with nothing playing, they play.
    pub fn enqueue(&mut self, songs: Vec<Arc<Song>>, next: bool) {
        if songs.is_empty() {
            return;
        }
        self.version += 1;
        if self.queue.current().is_none() {
            self.queue.replace(songs, &mut self.rng);
            self.start(0.0);
        } else if next {
            self.queue.insert_next(songs);
        } else {
            self.queue.add(songs);
        }
        self.prefetch();
    }

    /// Signed out: nothing plays and nothing is queued.
    pub fn clear(&mut self) {
        self.stop();
        self.send(Command::Shutdown);
        self.queue.replace(Vec::<Arc<Song>>::new(), &mut self.rng);
        self.message.clear();
        self.version += 1;
    }

    /// True once after Apple refused the sign-in, or there was none.
    pub fn take_sign_in(&mut self) -> bool {
        std::mem::take(&mut self.sign_in)
    }

    /// Plays `song` now. The list around it follows through [`Player::surround`].
    pub fn play(&mut self, song: Arc<Song>) {
        self.queue.replace([song], &mut self.rng);
        self.failures = 0;
        self.start(0.0);
    }

    /// Puts the playing song in its list, at `index`, without interrupting it. Ignored when
    /// something else plays by now.
    pub fn surround(&mut self, songs: Vec<Arc<Song>>, index: usize) {
        let same = songs.get(index).is_some_and(|s| self.queue.current() == Some(&**s));
        if !same || self.queue.len() != 1 {
            return;
        }
        let shuffle = self.queue.shuffle();
        self.queue.set_shuffle(false, &mut self.rng);
        self.queue.replace(songs, &mut self.rng);
        self.queue.jump(index);
        self.queue.set_shuffle(shuffle, &mut self.rng);
        self.version += 1;
        if self.state == State::Playing {
            self.prefetch();
        }
    }

    pub fn toggle(&mut self) {
        match self.state {
            State::Playing | State::Loading => {
                self.state = State::Paused;
                self.send(Command::Pause);
            }
            State::Paused if self.engine_up && !self.lost => {
                self.state = State::Playing;
                self.send(Command::Resume);
            }
            State::Paused => self.start(self.position),
            State::Stopped => self.start(0.0),
        }
    }

    pub fn next(&mut self) {
        self.failures = 0;
        if self.queue.advance(false) {
            self.start(0.0);
        } else {
            self.stop();
        }
    }

    pub fn previous(&mut self) {
        if self.position <= RESTART_AFTER && self.queue.retreat() {
            self.start(0.0);
        } else {
            self.seek(0.0);
        }
    }

    pub fn seek(&mut self, position: f64) {
        if self.state == State::Stopped {
            return;
        }
        self.position = position.clamp(0.0, self.duration.max(0.0));
        if self.engine_up {
            self.send(Command::Seek { position: self.position });
        }
    }

    pub fn set_volume(&mut self, volume: f64) {
        self.send(Command::SetVolume { volume: volume.clamp(0.0, 1.0) });
    }

    /// Plays on this output from now on; a song that plays moves there from its place.
    pub fn set_output(&mut self, device: Option<String>) {
        self.send(Command::SetOutput { device });
        if matches!(self.state, State::Playing | State::Loading) {
            self.start(self.position);
        }
    }

    pub fn toggle_shuffle(&mut self) {
        let on = !self.queue.shuffle();
        self.queue.set_shuffle(on, &mut self.rng);
        self.version += 1;
        self.prefetch();
    }

    pub fn cycle_repeat(&mut self) {
        self.queue.cycle_repeat();
        self.prefetch();
    }

    /// Takes in what the engine said; false when there was nothing.
    pub fn poll(&mut self) -> bool {
        let mut any = false;
        while let Some(event) = self.engine.try_recv() {
            self.on_event(event);
            any = true;
        }
        any
    }

    fn on_event(&mut self, event: Event) {
        match event {
            Event::Ready { .. } => self.engine_up = true,
            Event::Playing { catalog_id, position, duration, .. } if self.is_current(&catalog_id) => {
                (self.engine_up, self.restarted, self.failures) = (true, false, 0);
                self.message.clear();
                (self.position, self.duration) = (position, duration);
                // Paused while it was still loading: the engine is told again now that it can.
                if self.state == State::Paused {
                    self.send(Command::Pause);
                } else {
                    self.state = State::Playing;
                    self.prefetch();
                }
            }
            Event::Position { catalog_id, position, duration } if self.is_current(&catalog_id) => {
                (self.position, self.duration) = (position, duration);
            }
            Event::Paused { catalog_id, position } if self.is_current(&catalog_id) => {
                self.position = position;
                if self.state == State::Playing {
                    self.state = State::Paused;
                }
            }
            Event::Ended { catalog_id } if self.is_current(&catalog_id) => {
                if self.queue.advance(true) {
                    self.start(0.0);
                } else {
                    self.stop();
                }
            }
            Event::NoOutputDevice => self.message = "Connect speakers or headphones to play".into(),
            Event::Error { message, fatal: true, .. } => {
                self.engine_up = false;
                self.sign_in = needs_sign_in(&message);
                self.message = message;
                if self.state != State::Stopped {
                    self.state = State::Paused;
                }
            }
            // Nothing is wrong with the song, and the next one would fail too: stay on it.
            Event::Error { catalog_id: Some(id), message, .. } if self.is_current(&id) && message == NO_CONNECTION => {
                self.lost = true;
                self.message = message;
                if self.state != State::Stopped {
                    self.state = State::Paused;
                }
            }
            Event::Error { catalog_id: Some(id), message, .. } if self.is_current(&id) => {
                self.failures += 1;
                let name = self.queue.current().map(|s| s.name.clone()).unwrap_or_default();
                let told = format!("Could not play {name}: {message}");
                if self.failures < MAX_FAILURES && self.state != State::Paused && self.queue.advance(false) {
                    self.start(0.0);
                } else {
                    self.stop();
                }
                self.message = told;
            }
            Event::Exiting { reason } => {
                self.engine_up = false;
                if matches!(self.state, State::Playing | State::Loading) {
                    if self.restarted {
                        self.state = State::Paused;
                        self.message = format!("Playback stopped: {reason}");
                    } else {
                        self.start(self.position);
                        self.restarted = true;
                    }
                }
            }
            _ => {}
        }
    }

    /// Starts the current song, or the first after it that Apple Music can play.
    fn start(&mut self, position: f64) {
        self.version += 1;
        let mut position = position;
        for _ in 0..self.queue.len() {
            let Some(song) = self.queue.current() else { break };
            if let Some(id) = song.catalog_id.clone() {
                self.duration = f64::from(song.duration_ms) / 1000.0;
                self.position = position;
                self.plays += u64::from(position <= 0.0);
                self.state = State::Loading;
                (self.restarted, self.lost) = (false, false);
                self.message.clear();
                self.send(Command::Play { catalog_id: id, position: (position > 0.0).then_some(position) });
                return;
            }
            position = 0.0;
            if !self.queue.advance(false) {
                break;
            }
        }
        if self.queue.current().is_some() {
            self.stop();
            self.message = "Apple Music cannot play this song here".into();
        }
    }

    fn stop(&mut self) {
        self.state = State::Stopped;
        self.position = 0.0;
        self.send(Command::Stop);
    }

    fn prefetch(&mut self) {
        let catalog_ids = self.queue.upcoming_ids(PREFETCH);
        if self.engine_up && !catalog_ids.is_empty() {
            self.send(Command::Prefetch { catalog_ids });
        }
    }

    fn is_current(&self, id: &str) -> bool {
        self.queue.current().and_then(|s| s.catalog_id.as_deref()) == Some(id)
    }

    fn send(&mut self, cmd: Command) {
        if let Err(e) = self.engine.send(cmd) {
            self.state = State::Stopped;
            self.message = format!("The playback engine did not start: {e:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use farfromthetree_player::engine::RecordingEngine;

    fn song(id: &str) -> Arc<Song> {
        Arc::new(Song { catalog_id: (id != "-").then(|| id.into()), name: id.into(), duration_ms: 200_000, ..Song::default() })
    }

    fn playing(ids: &[&str], at: usize) -> Player<RecordingEngine> {
        let list: Vec<_> = ids.iter().map(|i| song(i)).collect();
        let mut p = Player::new(RecordingEngine::default());
        p.play(list[at].clone());
        p.surround(list, at);
        say(&mut p, Event::Ready { startup_ms: 1 });
        say(&mut p, started(ids[at], 0.0));
        p.engine.take_sent();
        p
    }

    fn started(id: &str, position: f64) -> Event {
        Event::Playing { catalog_id: id.into(), position, duration: 200.0, first_audio_ms: None }
    }

    fn at(id: &str, position: f64) -> Event {
        Event::Position { catalog_id: id.into(), position, duration: 200.0 }
    }

    fn say(p: &mut Player<RecordingEngine>, e: Event) {
        p.engine.events.push_back(e);
        assert!(p.poll());
    }

    fn play(id: &str, position: Option<f64>) -> Command {
        Command::Play { catalog_id: id.into(), position }
    }

    #[test]
    fn a_song_plays_at_once_and_its_list_follows_without_a_restart() {
        let list: Vec<_> = ["a", "b", "c", "d"].iter().map(|i| song(i)).collect();
        let mut p = Player::new(RecordingEngine::default());
        p.play(list[1].clone());
        p.surround(list, 1);
        assert_eq!(p.engine.take_sent(), [play("b", None)]);
        say(&mut p, Event::Ready { startup_ms: 1 });
        say(&mut p, started("b", 0.0));
        assert_eq!(p.state(), State::Playing);
        assert_eq!(p.engine.take_sent(), [Command::Prefetch { catalog_ids: vec!["c".into(), "d".into()] }]);
    }

    #[test]
    fn a_list_that_arrives_after_another_song_was_chosen_is_ignored() {
        let mut p = Player::new(RecordingEngine::default());
        p.play(song("x"));
        p.surround(vec![song("a"), song("b")], 0);
        assert_eq!(p.queue.len(), 1);
    }

    #[test]
    fn songs_follow_each_other_and_the_last_one_stops() {
        let mut p = playing(&["a", "b"], 0);
        say(&mut p, Event::Ended { catalog_id: "a".into() });
        assert_eq!(p.engine.take_sent(), [play("b", None)]);
        // The old song's late events do not touch the new one.
        say(&mut p, Event::Ended { catalog_id: "a".into() });
        assert_eq!(p.current().unwrap().name, "b");
        say(&mut p, started("b", 0.0));
        say(&mut p, Event::Ended { catalog_id: "b".into() });
        assert_eq!(p.state(), State::Stopped);
    }

    #[test]
    fn songs_apple_music_cannot_play_are_passed_over() {
        let mut p = playing(&["a", "-", "-", "b"], 0);
        p.next();
        assert_eq!(p.engine.take_sent(), [play("b", None)]);
        let mut p = playing(&["a", "-"], 0);
        p.next();
        assert_eq!(p.state(), State::Stopped);
        assert!(p.message().contains("cannot play"));
    }

    #[test]
    fn resuming_after_the_engine_left_continues_from_the_same_place() {
        let mut p = playing(&["a"], 0);
        say(&mut p, at("a", 61.5));
        p.toggle();
        assert_eq!(p.engine.take_sent(), [Command::Pause]);
        say(&mut p, Event::Exiting { reason: "idle".into() });
        assert_eq!(p.state(), State::Paused);
        p.seek(90.0);
        assert_eq!(p.engine.take_sent(), []);
        p.toggle();
        assert_eq!(p.engine.take_sent(), [play("a", Some(90.0))]);
    }

    #[test]
    fn an_engine_that_dies_while_playing_is_restarted_once() {
        let mut p = playing(&["a"], 0);
        say(&mut p, at("a", 30.0));
        say(&mut p, Event::Exiting { reason: "hung".into() });
        assert_eq!(p.engine.take_sent(), [play("a", Some(30.0))]);
        say(&mut p, Event::Exiting { reason: "hung".into() });
        assert_eq!(p.engine.take_sent(), []);
        assert_eq!(p.state(), State::Paused);
        assert!(p.message().contains("hung"));
    }

    #[test]
    fn pausing_while_a_song_loads_holds() {
        let mut p = Player::new(RecordingEngine::default());
        p.play(song("a"));
        p.toggle();
        p.engine.take_sent();
        say(&mut p, started("a", 0.0));
        assert_eq!(p.state(), State::Paused);
        assert_eq!(p.engine.take_sent(), [Command::Pause]);
    }

    #[test]
    fn a_refused_sign_in_asks_for_one_and_keeps_the_place() {
        let mut p = playing(&["a"], 0);
        say(&mut p, at("a", 12.0));
        say(&mut p, Event::Error { catalog_id: None, message: farfromthetree_protocol::SIGN_IN_REFUSED.into(), fatal: true });
        say(&mut p, Event::Exiting { reason: "error".into() });
        assert!(p.take_sign_in());
        assert!(!p.take_sign_in());
        assert_eq!(p.engine.take_sent(), []);
        p.toggle();
        assert_eq!(p.engine.take_sent(), [play("a", Some(12.0))]);
    }

    #[test]
    fn failing_songs_are_skipped_but_not_forever() {
        let mut p = playing(&["a", "b", "c", "d", "e"], 0);
        for id in ["a", "b", "c"] {
            say(&mut p, Event::Error { catalog_id: Some(id.into()), message: "no".into(), fatal: false });
        }
        assert_eq!(p.state(), State::Stopped);
        assert_eq!(p.current().unwrap().name, "c");
        assert!(p.message().contains("c: no"));
    }

    fn lost(id: Option<&str>) -> Event {
        Event::Error { catalog_id: id.map(Into::into), message: farfromthetree_protocol::NO_CONNECTION.into(), fatal: id.is_none() }
    }

    #[test]
    fn a_lost_connection_keeps_the_chosen_song_and_play_tries_it_again() {
        let mut p = playing(&["a", "b", "c"], 0);
        p.next();
        p.engine.take_sent();
        say(&mut p, lost(Some("b")));
        assert_eq!((p.current().unwrap().name.as_str(), p.state()), ("b", State::Paused));
        assert_eq!(p.message(), farfromthetree_protocol::NO_CONNECTION);
        assert_eq!(p.engine.take_sent(), []);
        // The engine is still up but holds no song: it is told to play, not to resume.
        p.toggle();
        assert_eq!(p.engine.take_sent(), [play("b", None)]);
        assert_eq!(p.message(), "");
        say(&mut p, started("b", 0.0));
        p.toggle();
        p.toggle();
        assert!(p.engine.take_sent().ends_with(&[Command::Pause, Command::Resume]));
    }

    #[test]
    fn a_song_cut_off_by_a_lost_connection_carries_on_from_its_place() {
        let mut p = playing(&["a", "b"], 0);
        say(&mut p, at("a", 42.0));
        say(&mut p, lost(Some("a")));
        p.toggle();
        assert_eq!(p.engine.take_sent(), [play("a", Some(42.0))]);
    }

    #[test]
    fn an_engine_that_cannot_start_offline_is_not_started_again_by_itself() {
        let mut p = Player::new(RecordingEngine::default());
        p.play(song("a"));
        p.engine.take_sent();
        say(&mut p, lost(None));
        say(&mut p, Event::Exiting { reason: "no connection".into() });
        assert_eq!(p.engine.take_sent(), []);
        assert_eq!((p.state(), p.message()), (State::Paused, farfromthetree_protocol::NO_CONNECTION));
        assert!(!p.take_sign_in());
        p.toggle();
        assert_eq!(p.engine.take_sent(), [play("a", None)]);
    }

    #[test]
    fn previous_restarts_a_song_that_has_played_a_while() {
        let mut p = playing(&["a", "b"], 1);
        say(&mut p, at("b", 10.0));
        p.previous();
        assert_eq!(p.engine.take_sent(), [Command::Seek { position: 0.0 }]);
        p.previous();
        assert_eq!(p.engine.take_sent(), [play("a", None)]);
    }

    #[test]
    fn queued_songs_go_where_asked_and_can_be_taken_out() {
        let mut p = playing(&["a", "b"], 0);
        p.enqueue(vec![song("n")], true);
        p.enqueue(vec![song("z")], false);
        let names = |p: &Player<_>| p.upcoming(9).map(|(i, s)| format!("{i}{}", s.name)).collect::<Vec<_>>();
        assert_eq!(names(&p), ["1n", "2b", "3z"]);
        p.engine.take_sent();
        p.remove(2);
        assert_eq!((names(&p), p.left()), (vec!["1n".into(), "2z".into()], 2));
        assert_eq!(p.engine.take_sent(), [Command::Prefetch { catalog_ids: vec!["n".into(), "z".into()] }]);
        p.jump(2);
        assert_eq!(p.engine.take_sent(), [play("z", None)]);
    }

    #[test]
    fn queueing_onto_nothing_plays_and_clearing_forgets_everything() {
        let mut p = Player::new(RecordingEngine::default());
        p.enqueue(vec![song("a"), song("b")], false);
        assert_eq!(p.engine.take_sent(), [play("a", None)]);
        p.clear();
        assert!(p.current().is_none() && p.left() == 0 && p.state() == State::Stopped);
        p.toggle();
        assert_eq!(p.engine.take_sent(), [Command::Stop, Command::Shutdown]);
    }

    #[test]
    fn a_song_started_again_is_a_new_play_and_one_carried_on_is_not() {
        let mut p = playing(&["a", "b"], 0);
        let first = p.plays();
        p.position = 40.0;
        p.set_output(Some("x".into()));
        assert_eq!(p.plays(), first, "it carries on from its place");
        p.next();
        p.jump(1);
        assert_eq!(p.plays(), first + 2);
    }

    #[test]
    fn a_new_output_moves_the_playing_song_there() {
        let mut p = playing(&["a"], 0);
        say(&mut p, at("a", 5.0));
        p.set_output(Some("dev".into()));
        assert_eq!(p.engine.take_sent(), [Command::SetOutput { device: Some("dev".into()) }, play("a", Some(5.0))]);
    }
}
