//! Media keys and the Windows media overlay (System Media Transport Controls), adapted from
//! Prestissimo. Windows ties them to a window, so they get an invisible one on a thread of its
//! own, which sleeps until a key or a change arrives. Start them with the first song, not at
//! launch: a session with nothing in it could take the play key from another app.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// A position further than this (seconds) from where the overlay has it is a jump, and forwarded.
const POSITION_JUMP: f64 = 2.0;
/// Durations closer than this (seconds) are the same.
const DURATION_SLACK: f64 = 1.0;
/// How long dropping [`MediaKeys`] waits for its thread; a stuck one ends with the process.
const STOP_WAIT: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKey {
    Play,
    Pause,
    Stop,
    Next,
    Previous,
}

/// Called on a Windows thread for each press.
pub type OnKey = Arc<dyn Fn(MediaKey) + Send + Sync>;
type Report = Box<dyn FnOnce(String) + Send>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Playing,
    Paused,
    Stopped,
}

/// What the overlay shows for a song; times in seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub status: Status,
    pub position: f64,
    pub duration: f64,
}

/// Lets through one forward per real change, and nothing for the progress ticks in between: the
/// overlay moves the position along by itself.
#[derive(Debug, Default)]
struct Dedup {
    last: Option<(Shown, Instant)>,
    /// The overlay may not show `last`: forward the next state whatever it is.
    unsure: bool,
}

impl Dedup {
    fn check(&mut self, now: Option<&Shown>, at: Instant) -> Option<Option<Shown>> {
        let unsure = std::mem::take(&mut self.unsure);
        let Some(now) = now else {
            return (self.last.take().is_some() || unsure).then_some(None);
        };
        if !unsure && self.last.as_ref().is_some_and(|(last, then)| !differs(last, now, at.saturating_duration_since(*then))) {
            return None;
        }
        self.last = Some((now.clone(), at));
        Some(Some(now.clone()))
    }
}

fn differs(last: &Shown, now: &Shown, since: Duration) -> bool {
    let moved = if last.status == Status::Playing { since.as_secs_f64() } else { 0.0 };
    (&last.title, &last.artist, &last.album, last.status) != (&now.title, &now.artist, &now.album, now.status)
        || (last.duration - now.duration).abs() > DURATION_SLACK
        || (now.position - last.position - moved).abs() > POSITION_JUMP
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the UI side and the window thread share.
#[derive(Debug, Default)]
struct Shared {
    /// The window's raw handle while its thread runs it; None once it goes away, so that no
    /// message is ever posted to a handle Windows may have handed to another window since.
    window: Mutex<Option<isize>>,
    /// A wake-up is already queued: one message per burst of changes.
    pending: AtomicBool,
    /// The overlay did not take a change (showing it failed, or its wake-up was refused): the
    /// next [`MediaKeys::update`] forwards the current state again, changed or not. While a song
    /// plays that is the next tick; otherwise the next key or event.
    resync: AtomicBool,
    /// Changes the overlay took (for tests and diagnostics).
    applied: AtomicU64,
}

impl Shared {
    /// Posts `msg` to the window; false when there is no window or its queue refused it.
    fn post(&self, msg: u32) -> bool {
        // Held while posting: the thread cannot let the window go meanwhile.
        let window = lock(&self.window);
        (*window).is_some_and(|w| platform::post(w, msg))
    }
}

/// Media keys and the overlay, for as long as this lives.
#[derive(Debug)]
pub struct MediaKeys {
    dedup: Mutex<Dedup>,
    tx: Sender<Option<Shown>>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    /// Disconnected once the thread has ended.
    done: Mutex<Receiver<()>>,
}

/// Starts them. `report` gets the reason should Windows refuse the overlay afterwards.
pub fn start(on_key: OnKey, report: impl FnOnce(String) + Send + 'static) -> anyhow::Result<MediaKeys> {
    let (tx, rx) = mpsc::channel();
    let (done_tx, done) = mpsc::channel();
    let shared = Arc::new(Shared::default());
    let thread = platform::spawn(on_key, rx, shared.clone(), done_tx, Box::new(report))?;
    Ok(MediaKeys { dedup: Mutex::default(), tx, shared, thread: Some(thread), done: Mutex::new(done) })
}

impl MediaKeys {
    /// Tells the overlay what is playing. Cheap: only real changes go further.
    pub fn update(&self, now: Option<&Shown>) {
        let change = {
            let mut dedup = lock(&self.dedup);
            dedup.unsure |= self.shared.resync.swap(false, Ordering::AcqRel);
            dedup.check(now, Instant::now())
        };
        let Some(change) = change else { return };
        if self.tx.send(change).is_err() {
            return;
        }
        if !self.shared.pending.swap(true, Ordering::AcqRel) && !self.shared.post(platform::WM_SHOW) {
            self.shared.pending.store(false, Ordering::Release);
            if lock(&self.shared.window).is_some() {
                self.shared.resync.store(true, Ordering::Release);
            }
        }
    }

    /// How many changes the overlay has taken.
    pub fn applied(&self) -> u64 {
        self.shared.applied.load(Ordering::Relaxed)
    }
}

impl Drop for MediaKeys {
    fn drop(&mut self) {
        let Some(thread) = self.thread.take() else { return };
        // WM_QUIT ends the thread's message loop; it then leaves the overlay and closes its window.
        let told = self.shared.post(platform::WM_QUIT);
        // A thread that could not be told is not waited for (it would never end), unless it is
        // ending by itself already (its window is gone); and none is waited for longer than
        // STOP_WAIT. A thread not joined is detached when its handle drops here, and the end of
        // the process ends it.
        if told || lock(&self.shared.window).is_none() {
            let done = self.done.get_mut().unwrap_or_else(|e| e.into_inner());
            if let Err(RecvTimeoutError::Disconnected) = done.recv_timeout(STOP_WAIT) {
                let _ = thread.join();
            }
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::{lock, Report, Shared, Shown, Status};
    use super::{MediaKey, OnKey};
    use std::sync::atomic::Ordering;
    use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
    use std::sync::Arc;
    use std::thread::JoinHandle;
    use windows::core::{w, HSTRING};
    use windows::Foundation::{TimeSpan, TypedEventHandler};
    use windows::Media::{
        MediaPlaybackStatus, MediaPlaybackType, SystemMediaTransportControls, SystemMediaTransportControlsButton,
        SystemMediaTransportControlsButtonPressedEventArgs, SystemMediaTransportControlsTimelineProperties,
    };
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::System::WinRT::{ISystemMediaTransportControlsInterop, RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW, PostMessageW, TranslateMessage, MSG, WM_APP, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };

    pub(super) use windows::Win32::UI::WindowsAndMessaging::WM_QUIT;
    /// "Changes are waiting in the channel."
    pub(super) const WM_SHOW: u32 = WM_APP + 1;

    pub(super) fn post(window: isize, msg: u32) -> bool {
        unsafe { PostMessageW(Some(HWND(window as *mut core::ffi::c_void)), msg, WPARAM(0), LPARAM(0)) }.is_ok()
    }

    /// `done` is dropped when the thread ends, however it ends. `report` gets why SMTC did not
    /// come up, should it not.
    pub(super) fn spawn(
        on_key: OnKey,
        rx: Receiver<Option<Shown>>,
        shared: Arc<Shared>,
        done: Sender<()>,
        report: Report,
    ) -> anyhow::Result<JoinHandle<()>> {
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new().name("media-keys".into()).spawn(move || {
            let _done = done;
            run(on_key, rx, &shared, ready_tx, report)
        })?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(thread),
            Ok(Err(e)) => {
                let _ = thread.join();
                anyhow::bail!("media keys: {e}")
            }
            Err(_) => {
                let _ = thread.join();
                anyhow::bail!("media keys: the thread stopped before its window existed")
            }
        }
    }

    fn run(on_key: OnKey, rx: Receiver<Option<Shown>>, shared: &Shared, ready: SyncSender<Result<(), String>>, report: Report) {
        // A multithreaded apartment: SMTC calls the button handler on a thread of its choosing,
        // and nothing here needs a single-threaded one.
        let com = unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok();
        match create_window() {
            Ok(hwnd) => {
                *lock(&shared.window) = Some(hwnd.0 as isize);
                let _ = ready.send(Ok(()));
                drop(ready);
                match Overlay::new(hwnd, on_key).map_err(|e| e.to_string()) {
                    // The overlay is left (and the handler removed) when it drops, at the end of
                    // this arm: before the window goes.
                    Ok(mut overlay) => pump(&mut overlay, &rx, shared),
                    Err(why) => report(why),
                }
                // No message may reach the handle from now on.
                *lock(&shared.window) = None;
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            Err(e) => {
                let _ = ready.send(Err(format!("creating its window failed: {e}")));
            }
        }
        if com {
            unsafe { RoUninitialize() };
        }
    }

    /// The window SMTC is tied to. A system class, so nothing to register: the window only
    /// stands for Farfromthetree and carries our wake-ups, which the loop handles before dispatching. It
    /// is never shown (no WS_VISIBLE, no ShowWindow), and as a tool window that cannot be
    /// activated it would stay out of the taskbar and Alt+Tab even if something showed it.
    fn create_window() -> windows::core::Result<HWND> {
        unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("Farfromthetree"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
        }
    }

    /// The thread's message loop. Blocks until a message comes: a change to show, WM_QUIT, or
    /// system traffic. GetMessageW returns 0 for WM_QUIT and -1 on failure; both end it.
    fn pump(overlay: &mut Overlay, rx: &Receiver<Option<Shown>>, shared: &Shared) {
        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
            if msg.message == WM_SHOW {
                // Cleared before draining (and a swap, so the drain sees every change sent before
                // the flag was last set): a change sent after the drain posts a new wake-up.
                shared.pending.swap(false, Ordering::AcqRel);
                if let Some(latest) = rx.try_iter().last() {
                    if overlay.show(latest.as_ref()).is_ok() {
                        shared.applied.fetch_add(1, Ordering::Relaxed);
                    } else {
                        // The overlay may now show anything: the UI side sends the current state
                        // again on its next update, changed or not.
                        shared.resync.store(true, Ordering::Release);
                    }
                }
                continue;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    /// The SMTC buttons Farfromthetree answers to.
    pub(super) fn media_key(button: SystemMediaTransportControlsButton) -> Option<MediaKey> {
        Some(match button {
            SystemMediaTransportControlsButton::Play => MediaKey::Play,
            SystemMediaTransportControlsButton::Pause => MediaKey::Pause,
            SystemMediaTransportControlsButton::Stop => MediaKey::Stop,
            SystemMediaTransportControlsButton::Next => MediaKey::Next,
            SystemMediaTransportControlsButton::Previous => MediaKey::Previous,
            _ => return None,
        })
    }

    /// SMTC time: 100 ns units. NaN and negatives count as 0.
    pub(super) fn span(seconds: f64) -> TimeSpan {
        TimeSpan { Duration: (seconds.max(0.0) * 10_000_000.0) as i64 }
    }

    fn timeline(position: f64, duration: f64) -> windows::core::Result<SystemMediaTransportControlsTimelineProperties> {
        let t = SystemMediaTransportControlsTimelineProperties::new()?;
        t.SetStartTime(span(0.0))?;
        t.SetEndTime(span(duration))?;
        t.SetPosition(span(if duration > 0.0 { position.min(duration) } else { position }))?;
        Ok(t)
    }

    struct Overlay {
        controls: SystemMediaTransportControls,
        token: i64,
        /// What the overlay shows now; None for nothing.
        on_screen: Option<Shown>,
    }

    impl Overlay {
        fn new(hwnd: HWND, on_key: OnKey) -> windows::core::Result<Overlay> {
            let interop = windows::core::factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
            let controls: SystemMediaTransportControls = unsafe { interop.GetForWindow(hwnd) }?;
            controls.SetIsPlayEnabled(true)?;
            controls.SetIsPauseEnabled(true)?;
            controls.SetIsStopEnabled(true)?;
            controls.SetIsNextEnabled(true)?;
            controls.SetIsPreviousEnabled(true)?;
            let handler = TypedEventHandler::<SystemMediaTransportControls, SystemMediaTransportControlsButtonPressedEventArgs>::new(
                move |_, args| {
                    if let Some(key) = args.as_ref().and_then(|a| a.Button().ok()).and_then(media_key) {
                        on_key(key);
                    }
                    Ok(())
                },
            );
            let token = controls.ButtonPressed(&handler)?;
            let mut overlay = Overlay { controls, token, on_screen: None };
            overlay.show(None)?;
            overlay.controls.SetIsEnabled(true)?;
            Ok(overlay)
        }

        /// Shows a song (title, artist, album, status, timeline), or nothing: status Stopped and
        /// an empty display.
        fn show(&mut self, shown: Option<&Shown>) -> windows::core::Result<()> {
            // Forgotten until this succeeds: after a failure part way through, the next call
            // sets everything again, the display included.
            let before = self.on_screen.take();
            let c = &self.controls;
            let Some(s) = shown else {
                c.SetPlaybackStatus(MediaPlaybackStatus::Stopped)?;
                let d = c.DisplayUpdater()?;
                d.ClearAll()?;
                d.Update()?;
                c.UpdateTimelineProperties(&timeline(0.0, 0.0)?)?;
                return Ok(());
            };
            let same_song = before.as_ref().is_some_and(|o| o.title == s.title && o.artist == s.artist && o.album == s.album);
            if !same_song {
                let d = c.DisplayUpdater()?;
                d.SetType(MediaPlaybackType::Music)?;
                let m = d.MusicProperties()?;
                m.SetTitle(&HSTRING::from(s.title.as_str()))?;
                m.SetArtist(&HSTRING::from(s.artist.as_str()))?;
                m.SetAlbumTitle(&HSTRING::from(s.album.as_str()))?;
                d.Update()?;
            }
            // The position before the status: the overlay moves it along from the moment the
            // status says playing.
            c.UpdateTimelineProperties(&timeline(s.position, s.duration)?)?;
            c.SetPlaybackStatus(match s.status {
                Status::Playing => MediaPlaybackStatus::Playing,
                Status::Paused => MediaPlaybackStatus::Paused,
                Status::Stopped => MediaPlaybackStatus::Stopped,
            })?;
            self.on_screen = Some(s.clone());
            Ok(())
        }
    }

    impl Drop for Overlay {
        fn drop(&mut self) {
            let _ = self.controls.RemoveButtonPressed(self.token);
            let _ = self.controls.SetPlaybackStatus(MediaPlaybackStatus::Closed);
            let _ = self.controls.SetIsEnabled(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(position: f64, status: Status) -> Shown {
        Shown { title: "t".into(), artist: "a".into(), album: "b".into(), status, position, duration: 200.0 }
    }

    #[test]
    fn progress_ticks_stay_home_and_changes_go_out() {
        let (mut d, t) = (Dedup::default(), Instant::now());
        let at = |s: f64| t + Duration::from_secs_f64(s);
        assert!(d.check(None, t).is_none());
        assert!(d.check(Some(&shown(0.0, Status::Playing)), t).is_some());
        for i in 1..400 {
            let s = f64::from(i) / 4.0;
            assert!(d.check(Some(&shown(s, Status::Playing)), at(s)).is_none());
        }
        assert!(d.check(Some(&shown(150.0, Status::Playing)), at(100.0)).is_some(), "a seek");
        assert!(d.check(Some(&shown(150.0, Status::Paused)), at(100.0)).is_some());
        assert!(d.check(Some(&shown(150.0, Status::Paused)), at(900.0)).is_none(), "paused stays put");
        assert_eq!(d.check(None, at(901.0)), Some(None));
        assert!(d.check(None, at(902.0)).is_none());
    }

    #[test]
    fn the_overlay_takes_a_song_and_lets_go() {
        let failed = Arc::new(Mutex::new(None));
        let f = failed.clone();
        let keys = start(Arc::new(|_| {}), move |why| *f.lock().unwrap() = Some(why)).unwrap();
        keys.update(Some(&shown(0.0, Status::Paused)));
        let until = Instant::now() + Duration::from_secs(5);
        while keys.applied() == 0 && failed.lock().unwrap().is_none() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        // A PC without a desktop session (some CI) has no overlay to take it.
        assert!(keys.applied() > 0 || failed.lock().unwrap().is_some());
        let t = Instant::now();
        drop(keys);
        assert!(t.elapsed() < STOP_WAIT);
    }
}
