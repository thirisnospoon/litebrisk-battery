<img src="assets/litebrisk-battery.png" alt="" width="96" height="96">

# Litebrisk Battery

See how your Windows laptop's battery is doing, how long the computer will really run, and
which power settings make it run longer.

A native app written in Rust on [GPUI](https://www.gpui.rs/). It reads the battery through
the documented Windows battery and power interfaces, keeps its history on your computer and
never talks to the network.

> [!WARNING]
> Early development. There is nothing to use yet: the app opens an empty window. The plan
> is in [docs/architecture.md](docs/architecture.md) and the decisions behind it in
> [docs/adr](docs/adr).

## Goals

- The app costs less battery than it can save. Its own background use is measured and
  published in [docs/budget.md](docs/budget.md), and checked on every change.
- Numbers come from the battery's controller and say so. What the hardware does not report
  is shown as unknown, never as zero; estimates are labelled as estimates.
- Power settings are never changed silently. Before a profile is applied you see every
  value that changes, on battery and plugged in; after, the values are read back and the
  change can be undone.
- History lives in one folder you can see, clean and move.

## Building

Windows 11 x64 (Windows 10 22H2 is untested), with the Rust toolchain pinned in
`rust-toolchain.toml` (rustup installs it on the first build).

```
cargo build --release
```

The binary is `target\release\litebrisk-battery.exe`. Checks and project tasks are
described in [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option. Third-party licenses are in
[THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).

Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed
as above, without any additional terms or conditions.
