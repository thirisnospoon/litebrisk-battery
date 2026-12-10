# Architecture

One process. The window, the tray icon and the collector that records battery history all
run in it; there is no service and nothing runs elevated. The setup is a second program,
run only to install, update or remove the app ([0009](adr/0009-installer.md)). Closing the window either exits
or leaves the collector running behind the tray icon, as the user chose; exiting stops
everything.

The collector reads the battery on its own thread. While the window is visible it polls
every few seconds. Otherwise it waits for the battery driver and Windows to report a
change, so a laptop that sits on AC with a full battery wakes it not at all
([budget.md](budget.md)). On battery it also reads every process's processor and graphics
time once a minute and keeps each program's share ([0004](adr/0004-app-usage.md)); a
program busy for 5 minutes in a row is passed to the window, which may notify through the
tray icon.

## Crates

| Crate | Owns | Depends on |
|---|---|---|
| `litebrisk-battery` | The window, the views, the tray. Thin: it wires library crates to views. | everything below, `gpui` |
| `setup` | The installer and uninstaller window, `litebrisk-battery-setup.exe`. | `install`, `platform`, `gpui` |
| `install` | Installing for the current user: the files the setup carries, the swap, the registry entries, shortcuts, removing it all. | `platform`, `store` |
| `update` | The update check against GitHub, the download and its signature ([0010](adr/0010-updates.md)). | `platform`, `serde_json` |
| `collector` | When to read the batteries, the snapshot the window shows, what goes into the history. | `domain`, `platform`, `store` |
| `store` | The data folder, its lock, settings, the log and the history database. | `domain`, `rusqlite`, `serde_json` |
| `domain` | Readings, charge state, health, battery identity. No I/O. | nothing |
| `platform` | Windows API calls: batteries, power state, schemes, the power mode, the battery saver level, the Lenovo mode through Lenovo's driver and notifications, the tray icon and its notifications, process times, window helpers, HTTPS through WinHTTP, SHA-256 and ECDSA through CNG, per-user registry values and shortcuts. All `unsafe` code. | `windows` |
| `xtask` | Project tasks: budget, layering, notices, release files, the update key. Not shipped. | `install`, `platform`, `update` |

Planned, each added with its first real use:

| Crate | Owns |
|---|---|
| `analytics` | Smoothing, the runtime forecast, sessions, diagnostics. |
| `power` | Power schemes: presets, the diff, applying, reading back, undo. |
| `reports` | `powercfg` battery and sleep reports: running it and reading the XML. |

`cargo xtask layers` enforces the rules:

- only `litebrisk-battery` and `setup` reach GPUI, so library crates are tested without a UI;
- `domain` depends on nothing in the workspace;
- only `platform` uses the Windows API directly.

## Decisions

The reasoning behind the design is in [adr](adr):

- [0001](adr/0001-ui-stack.md) UI on GPUI, no component library
- [0002](adr/0002-collection.md) Collecting battery readings: driver waits, power
  callbacks, polling only while visible
- [0003](adr/0003-storage.md) One data folder, one SQLite database
- [0004](adr/0004-app-usage.md) Which programs use the battery: per-process times once a
  minute on battery, shares not watts, notifications
- [0005](adr/0005-tray.md) Tray icon and closing to the tray
- [0006](adr/0006-power-mode.md) The Windows 11 power mode for each power source: read,
  switched on a click, read back, undone
- [0007](adr/0007-battery-saver.md) Battery saver on and off through the level at which it
  turns on
- [0008](adr/0008-lenovo-mode.md) The Lenovo mode Fn+Q switches, through Lenovo's energy
  driver, on Lenovo laptops only

What the battery drivers of tested machines report, and what the app shows when a value is
missing: [capabilities.md](capabilities.md).
