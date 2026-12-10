# 0009. The installer

Accepted, 2026-12-10.

## Decision

Releases ship `litebrisk-battery-<version>-setup.exe` next to the portable zip. It is a
small GPUI program in the same family as Litebrisk IDE's setup, in this app's colors, and
it installs for the current user only:

- Files go to `%LOCALAPPDATA%\Programs\Litebrisk Battery` unless the user picks another
  folder. No administrator rights, no restart, nothing in Program Files.
- It writes `HKCU\Software\Litebrisk Battery` (the folder, the version, the options) and the
  Apps & features entry under
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Litebrisk Battery`, with
  Uninstall and Modify.
- Options: a Start menu shortcut (on) and a desktop shortcut (off). Shortcuts are made with
  the shell's `IShellLinkW`, so no script or second program runs.
- The setup carries what it installs at its end: the app, the licenses and the notices, in
  a plain list of name, size and bytes followed by a length and a marker. The same exe
  without that tail is the uninstaller, copied into the folder as `uninstall.exe`.
- Run over an existing install, it updates it in place and keeps the options.
- `--update <pid>` waits for that process to exit (the app that started the update),
  installs, and starts the app again. `--silent` installs or uninstalls without a window.
- The uninstaller removes the files, the shortcuts and the registry entries. The data
  folder stays, and the last page says where it is; a box, off by default, deletes it too.
- If Litebrisk Battery is running from the folder, the setup says so and waits for the user
  to exit it from the notification area icon. It does not kill it.

The installer's `.manifest` says `asInvoker`: Windows otherwise guesses from the word
"setup" in the name that it needs administrator rights.

## Alternatives rejected

- **MSI or MSIX.** MSI needs a toolchain we do not otherwise use, and its per-user mode is
  awkward; MSIX needs a certificate to install at all.
- **Inno Setup or NSIS.** A second language and toolchain for a few hundred lines of work,
  and a look that does not match the family.
- **A zip inside the setup, unpacked with `tar`.** Starts a second program and needs an
  archive reader; three files do not need either.

## Failure modes

- A file cannot be written (disk full, the app still running): the step stops with the
  file named; the old install is left as it was, since new files are written next to the
  old ones and swapped in only when all of them are there.
- The uninstaller cannot delete the folder it runs from: it runs from a copy in the temp
  folder. Asking Windows to delete that copy at the next restart needs administrator
  rights, so the next run of any setup deletes it instead.
- A shortcut cannot be made: the step stops with its path named; the files and the
  registry entries are in place, so Try again finishes it.
- An old file is still open when the new one is in place: it stays as `<name>.old` and the
  next install removes it first.

## Threat model

The setup runs with the user's rights and writes only under the user's profile and
`HKCU`. Its tail is read with size limits (a name of at most 260 bytes, at most 16 files,
at most 64 MB in all) and names are plain file names, never paths, so a damaged or
tampered setup cannot write outside the install folder.
