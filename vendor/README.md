# Changed dependencies

`i-slint-renderer-software` is version 1.19.1 of [Slint's software renderer](https://crates.io/crates/i-slint-renderer-software),
copyright SixtyFPS GmbH, used under the GPL-3.0-only. `Cargo.toml` at the top puts it in place of the
published one. Changed on 2026-12-23 to draw small text sharply:

- `fonts/vectorfont.rs`: glyphs are hinted, so that bars and baselines fill whole pixels, and
  `set_text_smoothing` turns on ClearType-style smoothing for text lighter than its background.
- `api.rs`: makes `set_text_smoothing` and `TextSmoothing` public.

When updating Slint, copy the new version here and make these changes again, or drop the copy if Slint
does this itself by then. `crates/app/tests/text.rs` fails if they are missing.
