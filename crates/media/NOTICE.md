# Vendored code

These files are copied from [snowlark](https://github.com/snowlark-browser/snowlark)
(`crates/snowlark-media/src`), licensed under the Mozilla Public License 2.0, and stay under it.
Only `src/win/playready.rs` has changes (by Prestissimo, then by Farfromthetree), listed below:

- `src/cenc.rs`
- `src/fmp4.rs`
- `src/win/playready.rs`
- `src/win/protected_source.rs`

`src/win/mod.rs` keeps snowlark's `ensure_com` (MPL-2.0); `src/win/playready_service.rs` is a
stand-in for the one function the vendored files call from snowlark's service module. Every
file in this crate is under MPL-2.0, including those two; the rest of Farfromthetree is AGPL-3.0-only.

Changes made to the vendored files (MPL-2.0 asks for them to be stated):

- `src/win/playready.rs`, `protected_engine`: a new `endpoint` parameter, the Windows id of the
  audio output the engine plays on (`MF_AUDIO_RENDERER_ATTRIBUTE_ENDPOINT_ID`), and a one-line
  `default_key_id: None` in one of its tests. The engine is built inside that function, so the
  attribute cannot be set from outside it. Keep both when taking a newer copy from snowlark.
- `src/win/playready.rs` (Farfromthetree, 2026-12-23): `LEGACY` and `software_key_system`, the key system
  name Windows 10 needs, with a test; and `protected_engine` also sets the output through
  `IMFMediaEngineAudioEndpointId`, because Windows 10 ignores the attribute.
