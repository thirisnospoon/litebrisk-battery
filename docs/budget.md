# Budget

An app that helps a battery last must not drain it. These limits apply to the release build
and are checked by `cargo xtask budget` in CI. A change that goes over one is a bug unless
the pull request makes the case for raising it.

| Measure | Limit | Measured 2026-12-10 |
|---|---|---|
| `litebrisk-battery.exe` size | 20 MB | 7.4 MB |
| Process start to visible window, median | 500 ms | 318–341 ms |
| Idle private working set, 5 s after start | 80 MB | 20.6 MB |
| CPU time over 10 s, window visible | 20 ms | 0–31 ms, one run 140 ms: over, see below |
| Idle CPU time over 10 s, window hidden | 20 ms | 0 ms |
| Private working set with a year of history open | 100 MB | not measured yet |

Measured on the reference laptop: Lenovo 83HU, Ryzen 7 7735HS, Radeon 680M, 28 GB RAM
usable, Windows 11, NVMe SSD, on AC. The app reads the battery and shows Overview and
Health; there is no history view yet.

### Open: CPU while the window is visible

With the window visible the collector reads the battery every 2 s and the window redraws
when a shown value changes, which on a charging or discharging battery is nearly every
read. A redraw costs about 3 ms of CPU (47 ms over 30 s, one redraw per read). Most 10 s
measurements stay within 20 ms, but some do not, up to 140 ms, and the cause of those is
not found yet. The limit stands; this is a bug to fix, not a new budget.

The logo in the navigation is decoded once at start. Given to GPUI as an encoded PNG it was
decoded on every frame, which cost about 50 ms per redraw and 281 ms per 10 s.

## Wakeups

While nothing changes on screen the UI thread sleeps: no timers, no polling, no animation.
GPUI 0.2.2 woke it on every display refresh; the patched copy in `third_party/gpui` does
not (see `PATCHES.md` there).

The collector is the one part allowed to wake, and only as much as its job needs:

| State | Battery reads |
|---|---|
| Window visible | every 2–5 s |
| Window hidden or closed to the tray, on battery | when the driver reports a change in charge or power state, at most once every 60 s otherwise |
| Window hidden or closed to the tray, on AC, battery full | none until the power state changes |
| Sleep | none; the history gets a boundary at resume |

"When the driver reports a change" is the driver's own pace: the reference laptop's driver
ends a wait whenever its status changes, every 1–45 s while charging. The collector's
thread wakes for each, compares the status with the band and goes back to sleep; nothing
is written or shown unless the charge left the band or the state changed. Hidden, the
collector used 0 ms of CPU in 10 s on that laptop.

Collecting in the background must cost no more than 2% of the laptop's discharge rate
without the app, measured over an hour on battery with the screen at fixed brightness.
That test does not exist yet.

## How

`cargo xtask budget [--build] [--exe PATH] [--runs N]`

- Startup runs from the process creation time the system records to the moment the main
  window is visible. The first frame follows within a few milliseconds; an exact first-frame
  time needs a probe inside the app.
- Idle memory is the private working set: what Task Manager shows as "Memory". The full
  working set, shared pages included, is printed next to it.
- Idle CPU is the kernel and user time the process uses in 10 s while nothing happens.
  It is measured twice: with the window visible, then with it hidden as when the window is
  closed to the tray. The hidden window's private working set is printed too (18.7 MB).

The window icon, embedded in the executable and loaded when the window is created, adds
about 25 ms to the start: 236 ms median without it, 262 ms with it (2026-12-10, nine
launches each). Measurements taken while the laptop is busy run up to 400 ms; compare
numbers taken back to back.

The first run after a build is slower (383 ms median, one launch at 611 ms) while Windows
caches the new binary; later runs settle at about 250 ms.
