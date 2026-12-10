# 0010. Updates

Accepted, 2026-12-10.

## Decision

The app can tell the user that a new version is out, download it, check it and install it.
This is the first use of the network. It is off until the user turns it on in Settings
("Check for updates"), as the family standard requires.

- **Checking.** When on, once a day while the app runs: at least a minute after start, then
  24 hours after the last check, whose time is kept in `settings.json`. Turning the switch
  on checks at once. The check rides on the readings the app takes anyway, so it adds no
  timer. It asks GitHub for the latest release of `thirisnospoon/litebrisk-battery`:
  `https://api.github.com/repos/thirisnospoon/litebrisk-battery/releases/latest`. Nothing
  is sent but the request itself; no identifier, no version in a header.
- **Telling.** A newer version shows a line at the top of the window with What's new (the
  release page), Later and Download. Nothing is downloaded before the user clicks.
- **Downloading.** The setup of the new version and its signature file are saved in
  `updates\` in the data folder, with progress and Cancel. At most 64 MB, with a timeout
  for each step.
- **Checking the file.** `<setup>.sig` holds the version, the SHA-256 of the setup and an
  ECDSA P-256 signature over both, made with the project's update key. The public key is in
  the app. The update is refused unless the signature verifies, the hash matches and the
  version is the one offered and newer than the running one.
- **Installing.** The checked setup and its `.sig` stay in `updates\`; after a restart of
  the app the line offers them again. Install and restart checks the file again, starts the
  setup with `--update <pid>` and quits; the setup waits for the app to exit, installs and
  starts it again. The setup must outlive the app, so it is not put in the app's job
  object; it gets only the environment variables a Windows program needs. A copy that was
  not installed with the setup (the zip) gets the release page instead.

HTTP goes through WinHTTP, part of Windows, with TLS by Windows: no HTTP or TLS code in the
app and no second program. Hashing and the signature check use Windows CNG (`BCrypt`), so
no crypto crate is added either.

The key pair is made once with `cargo xtask update-key <file>`, which writes the private
key to a file outside the repository and prints the public key for
`crates/update/src/lib.rs`. `cargo xtask dist --key <file>` signs a release. Until a real
key is in the build, every download is refused as unverified and the line links to the
release page.

## Alternatives rejected

- **`curl.exe` and `tar.exe` from System32, as Litebrisk IDE does.** Two child processes,
  each a trust boundary with its own failure modes, where one documented API does.
- **ed25519 as in Litebrisk IDE.** Needs a crate; CNG has ECDSA P-256 built in.
- **Trusting HTTPS and the GitHub account alone.** A stolen account or token would ship to
  every user; the signing key lives on the owner's machine only.
- **Silent updates.** The standard rules them out.

## Failure modes

- No network, a timeout, GitHub rate limits: the check is tried again at the next interval;
  nothing is shown, the log gets the error class.
- A download that stops or is cancelled: the partial file is deleted.
- A file that fails the check: deleted; the line says the update could not be verified and
  links to the release page.
- The setup fails after the app quit: the old version stays in place (ADR 0009) and the
  setup's window says what happened.

## Threat model

The network answer is hostile until checked: the JSON is size-capped and parsed for three
fields, asset names must be plain file names, the download URL must be on github.com or
its release host over HTTPS, and only a signed setup ever runs. The app never runs
anything it downloaded without the user's click.
