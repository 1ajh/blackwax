# Blackwax: a native Rust Apple Music client for Windows

*"Blackwax" is a working name (black + vinyl). Change it in this file if you want another. It avoids "Apple" for trademark reasons.*

## Context

Cider costs money, Apple's Windows app is sluggish, and Sidra is an Electron wrapper. You want a fast, free, open-source client with no Electron, Chromium or webview in the player, few trackers, scrobbling, AMOLED black, some plugins, and a GitHub repo that accepts contributions.

**Your choices:** reuse Prestissimo's engine; one-time webview sign-in; dense-list layout; Discord Rich Presence and synced lyrics as the first plugins.

## What to know before approving

- **Unofficial.** It uses music.apple.com's private endpoints and public web token. Apple can break it, and it may conflict with their terms. The README will say so.
- **DRM stays intact.** Windows' PlayReady decrypts using your own subscription. No key extraction, ripping or downloads, and PRs adding them are declined.
- **Web-player quality (AAC).** No lossless or Atmos. Checked 2026-12-23: Apple lists PlayReady keys for its ALAC streams, but its licence server refuses them (status -1002) where it grants the AAC ones, and Windows reports no protected ALAC support.
- **Windows only**, 10 (2004+) and 11, because playback depends on Windows' PlayReady.
- **Licence is AGPL-3.0-only**, required by the reused code. The DRM files stay MPL-2.0. Slint is used under GPLv3, which AGPLv3 section 13 permits combining.
- **Upstream is two weeks old with few users.** Its code gets reviewed as it is imported, not trusted blindly.

## Approach

New repo at `C:\Coding\blackwax`, published as `1ajh/blackwax`. Import the needed crates from `addievo/prestissimo`, pinned to commit `dca393b`, keeping copyright and licence notices and stating our changes.

| Process | Job | Lifetime |
|---|---|---|
| `blackwax.exe` | Slint GUI, library, queue, plugins | While open |
| `blackwax-engine.exe` | PlayReady + Media Foundation playback | Only while needed |
| `blackwax-signin.exe` | Apple login in WebView2 | Exits after saving the token |

The engine is separate because Windows' DRM watchdog lives until its process exits. Upstream measured it at about a third of a CPU core. We shorten the 10-minute idle exit to about 60 seconds after pausing, and resume from the saved position.

### Crates

- **Imported, then trimmed and renamed:** `media`, `engine`, `protocol` (drop `control.rs`), `apple`, `library` (SQLite + FTS5 search).
- **Adapted from `crates/tui/src`:** `engine.rs` (`ProcessEngine`), `login.rs` (into the sign-in program), `media_keys.rs` (media keys and Windows overlay), `queue.rs`.
- **Not imported:** terminal UI, MCP server, cloud relay, audiobooks, DLL plugin host and marketplace, installer.
- **New:** `crates/app` (GUI), `crates/plugins`, `crates/scrobble`, `crates/secrets`.

### GUI

- **Slint**, compiled ahead of time and redrawn only on change. Compare its software and GPU renderers on a 50,000-row list, then ship the better one.
- Pure `#000000` background; hairline dividers instead of grey panels; one configurable accent colour.
- Sidebar (Songs, Albums, Artists, playlists), filter box, dense sortable table, player bar, toggleable lyrics/queue panel.
- Rows load from SQLite in pages. Network and disk work never runs on the UI thread.
- Keys: `/` search, `Enter` play, `Space` pause, arrows to move, `Ctrl+Left/Right` to skip, `Q` queue, `L` lyrics.

### Plugins

A `Plugin` trait receives track, playback and position events through a bounded queue on its own thread, so a slow plugin cannot stall the UI. Plugins are compiled in and toggled in Settings; contributors add one by PR. Running third-party scripts or DLLs is out of scope.

- **Discord Rich Presence:** local Discord pipe only, off by default.
- **Synced lyrics:** uses the existing `Client::lyrics`.
- **Scrobbling:** Last.fm (browser approval) and ListenBrainz (user token). Counts actual listening time: tracks over 30 s, after half the track or 4 minutes. Offline scrobbles are saved and retried without duplicates.

### Privacy

- No analytics, crash reporting or automatic update checks.
- All HTTP goes through one client with a host allowlist: Apple's API, licence and media hosts, plus Last.fm/ListenBrainz only when enabled. A test fails on any other host.
- Do not send Apple's play-activity reports. **Trade-off:** plays may not appear in Recently Played, Replay or recommendations.
- Block Apple's analytics hosts in the sign-in window where login still works, and delete its browser profile afterwards.
- Encrypt saved tokens with Windows DPAPI and never log them.
- Cannot be removed: Apple sees song and licence requests, and Windows' PlayReady may contact Microsoft for setup.

## Steps

1. **Toolchain.** Install Visual Studio 2022 Build Tools (C++ workload and Windows SDK) from Microsoft through winget. It is several GB and shows an admin prompt you must accept. C: has 105 GB free.
2. **Playback gate.** Build the pinned upstream engine unmodified in the scratchpad. You sign in to Apple yourself, then we play one song on this PC. Record CPU, memory and start time. **If protected playback fails on your Windows 10 setup and cannot be fixed, stop and come back to you before building anything else.**
3. **Import.** Create the workspace, import and review the crates, keep their tests passing, and add notices, DPAPI and the host allowlist.
4. **Thin GUI slice.** Sign in, sync the library, scroll songs, play, pause, seek and skip. Send you a build to try.
5. **Finish the player.** Albums, artists, playlists, catalogue search, queue, shuffle/repeat, media keys, output device, settings and error states.
6. **Plugins.** The plugin trait, then scrobbling, lyrics and Discord.
7. **Repo and release.** See below.

Logic is written test-first, with a commit per working piece. This design is also saved as `docs/design.md`.

**Later, not v1:** radio, music videos, library editing, script plugins, Linux/macOS.

## GitHub

- Create **public** `1ajh/blackwax` once step 4 works, so the first public version plays music. Approving this plan approves creating and pushing that repo.
- Commit with your GitHub noreply address so your personal email is not public.
- Add `README`, `LICENSE`, `NOTICE`, `CONTRIBUTING`, `SECURITY`, and issue and PR templates.
- CI on every PR: format, clippy, tests, dependency licence/security check, Windows build. No secrets are exposed to fork PRs.
- Protect `main`: outside changes come in as PRs, need passing CI, and you decide what merges.
- A version tag builds a portable zip with a SHA-256 checksum. It is unsigned, so SmartScreen may warn users. I ask before publishing the first release.

## Needed from you

- Accept the Build Tools admin prompt, and sign in to Apple when the window opens.
- Before step 6, create a Last.fm API key and a Discord application (both free). Last.fm values go into GitHub Actions secrets, never the repo; a secret shipped in a desktop app can still be extracted, so users can supply their own. ListenBrainz needs neither.

## Verification

- **Automated:** `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test --workspace --release`. Covers imported tests, scrobble rules, offline retries, queue, allowlist, token redaction and plugin isolation.
- **Real playback on this PC:** sign in, sync, play, seek, skip, natural track change, pause until the engine exits, resume, switch output, lose the network, expired sign-in.
- **Plugins:** confirm a real Last.fm and ListenBrainz scrobble, Discord presence, and lyric timing.
- **No browser engine:** confirm no `msedgewebview2.exe` child process and no WebView2 module in the player or engine after sign-in.
- **Privacy:** log hosts contacted during a listening session and compare with the allowlist.
- **Speed targets,** measured on release builds and published as measured, including misses:

| Measure | Target |
|---|---|
| Window usable, warm start | under 300 ms |
| Library search, 50,000 songs | under 16 ms |
| GUI CPU when idle | about 0% |
| GUI memory | under 100 MB |
| Next queued song | under 150 ms |
