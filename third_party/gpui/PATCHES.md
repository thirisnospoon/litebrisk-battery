# gpui 0.2.2, patched

GPUI from https://github.com/zed-industries/zed (`gpui` on crates.io), Apache-2.0,
release 0.2.2 without its examples, plus the changes below. The workspace uses it through
`[patch.crates-io]` in the root `Cargo.toml`. `README.md` is GPUI's own; the crate's docs
include it.

`App::window_invalidators_by_entity` kept an entry for every entity that was ever drawn or
notified, released ones too. In a long session the map grows by a few kilobytes a minute and
never shrinks. `src/app.rs` now removes an entry when no window tracks the entity any more,
when a notified entity has no window, and when the entity is released. The changed lines are
marked `patch:`.

On Windows a thread named `VSyncProvider` woke every window on every display refresh, 60 to
144 times a second, even when nothing needed drawing. `src/platform/windows/vsync.rs` adds
`FrameDemand`: the thread now blocks until a window receives a message other than
`WM_PAINT` or presents a frame, and stops ticking once a tick draws nothing
(`platform.rs`, `events.rs`, `window.rs`). The changed lines are marked `patch:`.

`src/taffy.rs` spells two literals as `0.0_f32` and `1.0_f32`: as a path dependency GPUI's
warnings show in every build, and the current compiler warns about the untyped ones.

This copy goes once a GPUI release has the fix.
