# Contributing

Bug reports and pull requests are welcome. For anything larger than a fix, open an issue
first so we can agree on the approach.

## Before a pull request

All of these run in CI and must pass:

```
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo xtask layers
cargo xtask notices --check
cargo deny check
cargo xtask budget --build
```

- `cargo xtask layers` checks which crates may depend on which
  ([docs/architecture.md](docs/architecture.md)).
- `cargo xtask notices` regenerates `THIRD-PARTY-NOTICES.txt`; run it after changing
  dependencies and commit the result.
- `cargo xtask budget` measures the release build against [docs/budget.md](docs/budget.md).
  A change that goes over a limit needs a reason in the pull request.
- `cargo xtask dist` builds the release files into `dist\`: the setup, a zip and
  `SHA256SUMS`. With `--key <file>` it also signs the setup for the update check
  ([docs/adr/0010-updates.md](docs/adr/0010-updates.md)); `cargo xtask update-key <file>`
  makes that key once, outside the repository.

## Code

- Logic goes in library crates that do not depend on GPUI and are tested on their own. The
  app crate wires them to the UI.
- No `unwrap` on data from disk, the network, a process, the user or a report.
- Never block the UI thread with I/O, a process or a lock.
- Every external call has a timeout and a defined behaviour when it fails.
- `unsafe` lives in `crates/platform` only, each block with a `// SAFETY:` comment.
- A decision that changes a trust boundary, the data model, a background job or network
  access gets an ADR in [docs/adr](docs/adr) before the code.

## Commits

One logical change per commit. The subject is short and says what changed ("Runtime: stop
the server when the app exits"); the body, when there is one, says why.
