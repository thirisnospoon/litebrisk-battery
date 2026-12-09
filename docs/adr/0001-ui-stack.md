# 0001. UI on GPUI, no component library

Accepted, 2026-12-09.

## Decision

The UI is written in Rust on GPUI, pinned to an exact crates.io release (`=0.2.2`). The app
draws with its own small set of widgets, charts included. There is no component library on
top of GPUI.

GPUI is patched in `third_party/gpui` (see `PATCHES.md` there). The copy goes once a
release has the fixes.

## Why

An app that helps a battery last must not drain it. The budget
([budget.md](../budget.md)) asks for a window that costs tens of megabytes, starts in
under half a second and does nothing while nothing changes. GPUI draws on the GPU through
DirectX, shapes text with DirectWrite and has no retained widget tree to keep in memory.

The UI needs a handful of widgets: buttons, a segmented control, cards, a table, a line
chart with gaps, a dialog. Writing them is less code than keeping up with a library's API.

## Rejected

- WebView2 (Tauri and similar): several processes and well over 100 MB before the app draws
  anything.
- gpui-component: dozens of dependencies and frequent breaking changes, for widgets this app
  mostly does not use.
- egui: immediate mode redraws continuously unless held back, no platform text shaping.
- Slint: GPL or a royalty-free license with attribution terms; this project is
  MIT OR Apache-2.0.
- Win32 or WinUI directly: ties every view to one platform and to a large binding layer.

## Consequences

- GPUI 0.x breaks its API between releases. The pin keeps builds reproducible; an update is
  a deliberate change with the budget run before and after.
- GPUI 0.2.2 on Windows wakes the UI thread on every display refresh even when nothing
  changes. For this app that is a defect, not a cost: it is fixed in the patched copy before
  any feature work.
- GPUI exposes almost nothing to screen readers. Keyboard navigation, visible focus,
  contrast and text for every state that a color shows are done in the app; screen reader
  support waits for GPUI and is listed as a known limitation.
