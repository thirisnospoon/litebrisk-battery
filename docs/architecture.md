# Architecture

One process. The window, the tray icon and the collector that records battery history all
run in it; there is no service and nothing runs elevated. Closing the window either exits
or leaves the collector running behind the tray icon, as the user chose; exiting stops
everything.

The collector reads the battery on its own thread. While the window is visible it polls
every few seconds. Otherwise it waits for the battery driver and Windows to report a
change, so a laptop that sits on AC with a full battery wakes it not at all
([budget.md](budget.md)).

## Crates

| Crate | Owns | Depends on |
|---|---|---|
| `litebrisk-battery` | The window, the views, the tray. Thin: it wires library crates to views. | everything below, `gpui` |
| `collector` | When to read the batteries, the snapshot the window shows, what goes into the history. | `domain`, `platform`, `store` |
| `store` | The data folder, its lock and the history database. | `domain`, `rusqlite` |
| `domain` | Readings, charge state, health, battery identity. No I/O. | nothing |
| `platform` | Windows API calls: batteries, power state, schemes and notifications, the tray icon, process facts. All `unsafe` code. | `windows` |
| `xtask` | Project tasks: budget, layering, notices. Not shipped. | `platform` |

Planned, each added with its first real use:

| Crate | Owns |
|---|---|
| `analytics` | Smoothing, the runtime forecast, sessions, diagnostics. |
| `power` | Power schemes: presets, the diff, applying, reading back, undo. |
| `reports` | `powercfg` battery and sleep reports: running it and reading the XML. |

`cargo xtask layers` enforces the rules:

- only `litebrisk-battery` reaches GPUI, so library crates are tested without a UI;
- `domain` depends on nothing in the workspace;
- only `platform` uses the Windows API directly.

## Decisions

The reasoning behind the design is in [adr](adr):

- [0001](adr/0001-ui-stack.md) UI on GPUI, no component library
- [0002](adr/0002-collection.md) Collecting battery readings: driver waits, power
  callbacks, polling only while visible
- [0003](adr/0003-storage.md) One data folder, one SQLite database

What the battery drivers of tested machines report, and what the app shows when a value is
missing: [capabilities.md](capabilities.md).
