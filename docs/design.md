# How Farfromthetree is built

Goals, in order: play Apple Music reliably, start and react at once, send nothing that is not needed.

## Three programs

| Program | Job | Lives |
|---|---|---|
| `farfromthetree.exe` | Window, library, queue, plugins | While it is open |
| `farfromthetree-engine.exe` | Playback through Media Foundation and PlayReady | While songs play, and a minute after |
| `farfromthetree-signin.exe` | Apple's sign-in page in WebView2 | Until signed in |

The engine is separate because Windows' DRM watchdog keeps working until the process that started it
ends. The two talk in lines of JSON over standard input and output (`crates/protocol`).

## Threads in the window

The interface thread draws and nothing else: no network, no database.

- The **library thread** (`worker.rs`) owns the database. The list asks it for pages of 128 rows.
  Every request carries a generation number, and answers to an old one are dropped.
- **Apple Music** requests (`catalog.rs`, lyrics, sync) each run on a thread that ends with them.
- **Covers** (`home.rs`) are fetched and decoded by six threads when they first come on screen, at the
  size they are drawn. The latest 160 are kept in memory and none on disk.
- **Plugins** have a thread each and a short queue that is never waited on.

Slint draws in software. Its GPU renderer took a second and 145 MB to start, against 40 ms and 8 MB.

## Size and contrast

`access.rs` multiplies the monitor's scale by the chosen percentage and hands the result to Slint as
the window's scale, so layout, text and covers are all drawn at their real size. Slint resets the
scale when the window changes monitors, so it is set again whenever it differs. `ui_tests.rs` works
the window by keyboard without opening one, and checks the contrast of the colours.

Two things about Slint to know when adding controls. A text inside a control that has a label of its
own must be a `Quiet`, or a screen reader reads it twice. And the row menu is a `PopupWindow`, because
Slint's own menu tells a screen reader nothing.

## Playing a song

`player.rs` holds the state and decides what to tell the engine. It knows nothing of the interface, so
its tests use a recording engine. The next two songs are prepared ahead, which makes skipping instant.
When the engine dies under a song it is started again once, at the same place.

Songs are 256 kbps AAC. Apple lists lossless streams, but its licence server refuses their keys to
PlayReady on Windows (checked December 2026).

## Scrobbling

A song counts when it is longer than 30 seconds and half of it, or four minutes, was really heard.
Seeking and pausing do not count. A scrobble is written to disk before it is sent and removed once the
service has it. Both services recognise one sent twice by its start time.

## Privacy

`crates/net` is the only way to make a request. It checks the host where names are resolved, so
redirects are covered. Sign-ins are encrypted with DPAPI (`crates/secrets`).

## Later, maybe

Radio, library editing, plugins from outside the program.
