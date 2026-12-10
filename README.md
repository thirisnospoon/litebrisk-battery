<p align="center">
  <img src="assets/litebrisk-battery.png" width="96" height="96" alt="Litebrisk Battery logo">
</p>

<h1 align="center">Litebrisk Battery: see how your laptop battery is really doing</h1>

<p align="center">
  A small native app for Windows laptops that shows the battery's health, where the charge
  goes and how long the computer will really run, without costing more battery than it saves.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/platform-Windows%2011%20x64-blue" alt="Platform: Windows 11 x64">
  <img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-green" alt="License: MIT or Apache-2.0">
  <img src="https://img.shields.io/badge/status-early%20development-orange" alt="Status: early development">
</p>

<p align="center">
  <a href="#building-from-source">Build from source</a>
  · <a href="#frequently-asked-questions">FAQ</a>
  · <a href="docs/architecture.md">Architecture</a>
  · <a href="CHANGELOG.md">Changelog</a>
</p>

Litebrisk Battery reads the battery the way Windows itself does, through the documented
battery and power interfaces, and tells you in plain words what it found: how much the
battery holds compared to when it was new, how fast it is charging or draining, and what
the power settings are doing. No account, no services, and no network unless you turn on
the update check. The app is written in Rust on [GPUI](https://www.gpui.rs/), the
GPU-rendered UI framework behind the Zed editor.
It is an 8 MB executable that idles at about 20 MB of memory and no CPU. A battery app
that drains the battery would be a bit embarrassing, so we measure.

> [!WARNING]
> **Litebrisk Battery is in early development and there is no release yet.** You can build
> it from source and see the charge, the power going in or out, the battery's health and
> which programs drain it, with every reading kept on your computer. Charts, the runtime
> forecast and power profiles are next. The history format may change between versions.
> Bug reports are welcome: [open an issue](https://github.com/thirisnospoon/litebrisk-battery/issues).

![Litebrisk Battery showing the charge, the energy in the battery, the power going in and the power source](docs/images/litebrisk-battery.png)

## Why Litebrisk Battery?

Windows knows a lot about your battery and tells you very little of it. The full story is
in `powercfg /batteryreport`, an HTML file that is accurate, complete and opened by nobody
twice. Vendor utilities show more, next to an upsell, a news feed and four background
services.

- **Honest numbers.** Values come from the battery's controller and say so. What the
  hardware does not report is shown as unknown, never as zero; estimates are labelled as
  estimates. A battery that reports more than its design capacity shows 100%: batteries
  measure themselves within a few percent, so that means no measurable wear.
- **Small and quiet.** No Electron, no browser engine, no background service. The battery
  is read every few seconds only while you look at it; otherwise the app waits for the
  driver to say something changed, and uses no CPU at all while nothing does.
- **One folder.** The history, settings and logs live in `%USERPROFILE%\Litebrisk Battery`,
  a folder you can see, measure, clean and move.
- **Careful with settings.** Power settings are never changed behind your back. When power
  profiles arrive, every value that changes is shown first, read back after, and can be
  undone.

## What it does today

- Overview: the charge in percent and watt-hours, whether the battery is charging, the
  power going in or out and the power source, and a chart of the charge
  over the last 24 hours with the time plugged in shaded. Gaps where the laptop slept stay
  gaps; we do not draw a line through readings nobody took.
- The Windows 11 power mode (Best power efficiency, Balanced, Best performance), one for
  plugged in and one for battery, read back after the change, with Undo. The same lists
  Windows has in Settings, one click closer.
- On Lenovo IdeaPad, Yoga and Slim laptops, the mode Fn+Q switches, for when the
  keyboard in front of you has no Fn key. It goes through Lenovo's own driver, and the
  row only appears where that driver answers. Lenovo Vantage may switch it back; we let
  it.
- Battery saver on or off. Windows has no switch for it that other programs may use, so
  on means the level at which it turns on by itself goes to 100%, and off puts the old
  level back.
- Health: the battery's full-charge capacity against its design capacity, drawn as a bar,
  wear, charge cycles, chemistry and manufacturer, for each battery in the machine.
- Programs on battery: which programs did the processor and graphics work while the
  laptop ran on battery, over the last 24 hours, 7 days or 30 days. It is a share of the
  work, not watts, because Windows does not measure watts per program and we would rather
  not make them up.
- A notification when a program keeps the laptop busy on battery for 5 minutes, at most
  once every 3 hours per program, with a "Don't notify" for the ones you meant to run.
- A notification area icon with the charge; closing the window keeps the app there.
- A setup that installs the app for your account only: no administrator rights, a Start
  menu shortcut, an entry in Installed apps. Uninstalling leaves your history and settings
  unless you tick the box that deletes them.
- An update check, off until you turn it on in Settings. Once a day it asks GitHub for the
  latest release and says when one is out; it downloads only when you click Download, and
  runs the new setup only after checking the project's signature on it.
- Keeps every reading, power change and sleep in a local SQLite database, for the history
  views to come. Writes are batched, so the disk is not woken for every reading.
- Light and dark themes following Windows, keyboard navigation (Ctrl+1 to Ctrl+5 switch
  pages), and a window that does nothing while nothing changes.

### What it does not do (yet)

- No discharge sessions, runtime forecast or longer charts yet. The readings they need
  are already being kept.
- No power profiles yet.
- No charge limit, fan or overclocking controls, and no writes to the laptop's embedded
  controller. Nobody wants a battery app to be the reason the fan stopped.
- No release builds yet. Windows 10 is untested.

## Performance and memory usage

Measured with `cargo xtask budget` on the release build, Windows 11, Ryzen 7 7735HS,
Radeon 680M, 28 GB RAM, with an empty data folder.

| Metric | Measured | Limit checked in CI |
|---|---|---|
| `litebrisk-battery.exe` size | 8.1 MB | 20 MB |
| Startup, process start to visible window | 0.26 s | 0.5 s |
| App process, idle, private working set | 21.5 MB | 80 MB |
| CPU over 10 s, window hidden | 0 ms | 20 ms |
| CPU over 10 s, window visible, battery read every 2 s | 0 ms | 20 ms |

With the window hidden the app has no timers: it sleeps until the battery driver or
Windows reports a change. On battery it also reads which programs are working, once a
minute, for about 10 ms of CPU. The goal for collecting in the background is at most 2% of
the laptop's discharge rate without the app.

Details and method: [docs/budget.md](docs/budget.md).

## Building from source

You need Windows 11 x64 and the Rust toolchain; `rust-toolchain.toml` pins the version and
rustup installs it on the first build.

```powershell
git clone https://github.com/thirisnospoon/litebrisk-battery
cd litebrisk-battery
cargo run --release -p litebrisk-battery
```

The first release build takes a few minutes; the result is
`target\release\litebrisk-battery.exe`. It needs no installation and no administrator
rights.

The data folder defaults to `%USERPROFILE%\Litebrisk Battery`. Set `LITEBRISK_BATTERY_DATA`
to use another one, or put an empty file named `portable` next to the executable to keep
everything in a `Litebrisk Battery` folder beside it.

`cargo xtask dist` builds the setup and a zip of the same files into `dist\`.

`cargo run -p platform --example probe` prints what your battery reports, without serial
numbers. Checks and project tasks are described in [CONTRIBUTING.md](CONTRIBUTING.md).

## Architecture

The UI is one GPUI crate; everything else is a plain Rust library tested without a window.
The battery is read on a background thread of its own, and every Windows API call and all
`unsafe` code live in one crate.

| Crate | Purpose |
|---|---|
| `litebrisk-battery` | Window, pages, wiring |
| `collector` | Reading the batteries, power notifications and programs' work, deciding when to read and what to keep |
| `store` | The data folder, settings, the SQLite history and the log |
| `platform` | Every Windows API call and all `unsafe` |
| `domain` | Types and rules, no I/O |

Design notes are in [docs/architecture.md](docs/architecture.md) and the decisions behind
them in [docs/adr](docs/adr).

## Frequently asked questions

**What is Litebrisk Battery?**
A native Windows app that shows how a laptop's battery is doing: its charge, its health
and where the energy goes. Free and open source.

**Does it need administrator rights?**
No. It reads the battery and power state the way any program may. A few system processes
cannot be measured without administrator rights; their work is shown together as "System
and services".

**How does it know which program drains the battery?**
Once a minute, on battery, it reads how much processor and graphics time each program
used. That is the part of the drain a program controls. The screen and Wi-Fi drain the
battery too and belong to no program.

**Does it send anything anywhere?**
Only if you turn on Check for updates in Settings. Then, once a day, it asks GitHub for
the latest release of this repository. The request carries nothing about you or your
computer, and nothing is downloaded until you click Download.

**Why does Health stop at 100%?**
Some batteries, new ones especially, report a full-charge capacity a little above their
design capacity. Batteries measure their capacity within a few percent, so that means no
measurable wear, and the app shows 100%. The exact figures are under Health.

**Will it make my battery last longer?**
By itself, no. It shows where the charge goes, which is the part you can act on. Power
profiles that change the settings, with a preview and undo, come later.

**Can I use it on a desktop?**
It runs, and tells you there is no battery. Accurate, if not very useful.

**How is it different from the battery report or my laptop maker's utility?**
`powercfg /batteryreport` is a snapshot you generate by hand. Vendor utilities cover one
brand and bring their own services. Litebrisk Battery keeps a history by itself, works on
any laptop Windows can read a battery from, and stays out of the way. It is also far less
mature.

## Related

Litebrisk Battery is part of the Litebrisk family of small native tools, next to
[Litebrisk IDE](https://github.com/thirisnospoon/litebrisk-ide), a lightweight Python IDE,
and [Litebrisk LLM](https://github.com/thirisnospoon/litebrisk-llm), for running language
models locally.

## Contributing

Issues and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) for the checks
a change must pass. Bug reports may be emotional, as long as they include the laptop model,
the Windows version and what the app showed.

Security issues: see [SECURITY.md](SECURITY.md).

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option. Third-party licenses are in
[THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).

Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed
as above, without any additional terms or conditions.
