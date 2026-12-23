# Contributing

Bug reports, ideas and pull requests are welcome. For anything large, open an issue first so nobody
builds the wrong thing.

## Pull requests

1. Fork, branch from `main`, and keep each pull request to one change.
2. Run what CI runs:

   ```
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace --release
   ```

3. Say what changed and how you tried it. Playback cannot be tested by CI, so say which song
   actions you tried by hand.

A maintainer reviews and merges. By contributing you agree that your work is under the repository's
licence, AGPL-3.0-only (MPL-2.0 in `crates/media`).

## What is not accepted

- Anything that extracts keys, saves or decrypts songs, or gets around DRM or the subscription
- Analytics, tracking, or a new host without a feature the user turned on
- A webview, or a browser engine, in the player
- Network or disk work on the interface thread

## Finding your way

[docs/design.md](docs/design.md) explains the parts. In short:

| | |
|---|---|
| `crates/app` | The window (`ui/main.slint`) and what its buttons do |
| `crates/plugins` | Scrobbling and Discord |
| `crates/player` | Queue, engine process, media keys, audio outputs |
| `crates/engine`, `crates/media` | Playback through Media Foundation and PlayReady |
| `crates/apple` | Apple Music's web interface |
| `crates/library` | The local copy of the library, and search |
| `crates/signin` | The sign-in window |
| `crates/net`, `crates/secrets` | The allowed hosts; encrypted sign-ins |

## Adding a plugin

Implement `Plugin` from `crates/plugins/src/lib.rs`:

```rust
struct Hello;

impl Plugin for Hello {
    fn update(&mut self, now: &Now) {
        // now.track, now.playing, now.position ...
    }
}
```

Each plugin has its own thread and gets the whole state each time, so it may be slow and may miss
updates. Give it an entry in `crates/app/src/plugins.rs` and a row in the settings panel. If it uses
the network, add its hosts to `crates/net` and make requests through that crate only. New plugins
are off until the user turns them on.
