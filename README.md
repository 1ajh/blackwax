<img src="assets/logo.svg" width="160" alt="A grinning, glossy apple speeding away from a small tree">

# Farfromthetree

A small, fast Apple Music player for Windows, written in Rust. No Electron, no Chromium, and no
webview in the player. True black, keyboard friendly, free and open source.

> **Unofficial.** Farfromthetree is not made or endorsed by Apple. It uses the same private web interface
> as music.apple.com, so Apple can break it at any time, and using it may conflict with Apple's
> terms. You need your own Apple Music subscription.

## What it does

- **Home** with Apple Music's picks for you: your mixes, new releases, what you played lately
- Artist and album names are links, to pages with top songs, albums, singles and similar artists
- The playing song's cover under the sidebar, if you want it there
- Your library as a dense, sortable list: songs, albums, artists and playlists
- Instant filtering, and search of all of Apple Music
- Queue, shuffle, repeat, media keys, and a choice of audio output
- Lyrics that follow the song; click a line to jump to it
- Scrobbling to **Last.fm** and **ListenBrainz**, kept while you are offline and sent later
- **Discord** Rich Presence, off unless you turn it on
- A pure black theme with a choice of accent colours

It does not do lossless or Atmos (Apple only licenses 256 kbps AAC to this kind of player), radio,
videos, library editing, or anything but Windows. It never downloads or decrypts songs itself:
Windows' own PlayReady plays them. Changes that work around that are not accepted.

## Speed

Measured on one Windows 10 PC, release build, library of about 2,200 songs unless stated:

| | Measured |
|---|---|
| List ready after launch (warm) | about 40 ms |
| Search in 50,000 songs, 95th percentile | 0.8 ms |
| Next song in the queue, press to sound | about 25 ms |
| First song after launch, press to sound | about 1 s |
| Window's memory (private) | 8 to 12 MB, about 18 MB with Home's covers |
| Window's CPU when idle | 0% |
| Playback engine's memory, only while playing | about 140 MB |

The engine is a process of its own. It exits a minute after you pause and picks up where you were.

## Privacy

- No analytics, crash reports or update checks.
- The player and its engine can only reach Apple's hosts, and Last.fm or ListenBrainz once you
  connect them. Discord is reached through the app on your PC.
- The sign-in window shows Apple's own page. It blocks Apple's metrics hosts and deletes its browser
  data when it is done.
- Apple is not sent play reports. The price: songs you play here may not show up in Recently
  Played, Replay or your recommendations.
- Sign-ins are encrypted by Windows for your account and never logged.
- What cannot be avoided: Apple sees which songs you ask for, and Windows may contact Microsoft to
  set up PlayReady.

Signing in uses Apple's own page, in a separate program that is the only one with a webview
(Microsoft WebView2). It closes when you are signed in. Farfromthetree never sees your password.

## Install

There is no release yet. To build it you need Windows 10 (2004 or later) or 11,
[Rust](https://rustup.rs) 1.95 or later, and the Visual Studio C++ build tools with a Windows SDK:

```
git clone https://github.com/1ajh/farfromthetree
cd farfromthetree
cargo build --release --workspace
target\release\farfromthetree.exe
```

## Keys

| Key | |
|---|---|
| `/` | Filter the list |
| `Ctrl+Enter` in the filter | Search Apple Music |
| `Enter` | Play or open the row |
| `Space` | Play or pause |
| `Ctrl+Left`, `Ctrl+Right` | Previous, next |
| `Backspace`, `Alt+Left` | Back |
| `Q`, `L`, `Esc` | Queue, lyrics, close the panel |
| `C` | Show or hide the album cover |

Right-click a row to play it next or add it to the queue.

## Plugins

Turn them on in Settings. ListenBrainz needs the token from your
[settings page](https://listenbrainz.org/settings/). A build without its own Last.fm key asks for
[one of yours](https://www.last.fm/api/account/create): making one needs Last.fm Pro, but it
[keeps scrobbling](https://support.last.fm/t/api-keys-will-require-pro-from-1st-december/121030)
when Pro ends. Discord needs only its desktop app.

Without a key, [Pano Scrobbler](https://github.com/kawaiiDango/pano-scrobbler) can scrobble to Last.fm
instead. It is a separate free app that reads the song from Windows' media overlay: play something,
then allow Farfromthetree in its list of apps. Leave scrobbling off here, or plays count twice.

Plugins are part of the program. [CONTRIBUTING.md](CONTRIBUTING.md) shows how to add one.

## Licence

[AGPL-3.0-only](LICENSE); the files in `crates/media` are MPL-2.0. Playback, the Apple Music client
and the library come from [Prestissimo](https://github.com/addievo/prestissimo). The interface uses
[Slint](https://slint.dev) under the GPL. Details are in [NOTICE.md](NOTICE.md).
