# 0006. The Windows power mode

Accepted, 2026-12-10.

## Decision

Overview shows the Windows 11 power mode (Best power efficiency, Balanced, Best
performance) for each power source, plugged in and on battery, marks the one in use, and
lets the user pick another for either. It
is the same setting as Settings › System › Power & battery › Power mode, and the one many
laptops' firmware listens to: ThinkPads, and AMD laptops whose BIOS turns on AMD's platform
power management, change their power and cooling limits with it.

- **Reading** uses `PowerGetUserConfiguredACPowerMode` and
  `PowerGetUserConfiguredDCPowerMode`, the mode kept for each source, and the documented
  `PowerRegisterForEffectivePowerModeNotifications` to hear about changes, whoever made
  them: the user in Settings, a key on the keyboard, a vendor utility.
- **Writing** uses `PowerSetUserConfiguredACPowerMode` and
  `PowerSetUserConfiguredDCPowerMode`, the functions behind the two power mode lists in
  Settings on Windows 11 24H2. They need no administrator rights.
- Windows builds without them keep only the mode of the source in use. There the page
  falls back to `PowerGetActualOverlayScheme` and `PowerSetActiveOverlayScheme` and shows
  the source in use only.
- After a change the mode is read back. If Windows reports another mode, the page says the
  change did not hold instead of showing the requested one.
- The mode the user changed from is shown with Undo until the next change.
- Nothing changes the mode except a click. No profile, schedule or rule changes it in this
  decision; one that does needs its own.

These functions are exported by `powrprof.dll` and used by several power tools, but not
documented. They are looked up at run time; when they are missing or fail, the mode is
shown read-only with a link to the Settings page.

The mode is offered only when the active power plan is Balanced or derived from it, as
Windows does: on other plans Windows hides the slider, and the page says why.

## Alternatives rejected

- **Only a link to Settings.** Safe, but the point of the page is to change what makes the
  battery last from one place.
- **Vendor modes through WMI or vendor drivers.** Most need administrator rights, differ
  per model and generation, and can only be verified on hardware we have. They are a
  separate decision. On machines whose firmware follows the Windows mode, this one already
  reaches the same limits.
- **Switching power plans instead.** Windows 11 ships one plan; custom plans hide the mode
  slider and are what the Profiles page will handle, with its own decision.

## Failure modes

- The functions are missing in a future Windows: read-only, with the link.
- Another program changes the mode right after us: the notification shows its value; we
  do not change it back.
- Windows refuses the change (a policy, a plan without the slider): the readback shows the
  old mode and the page says the change did not hold.
- Only the overlay functions exist and the power source changes between the click and
  the write: the write is refused for a source not in use, and the page says the change
  did not hold.

## Threat model

The setting is the user's own and writable without elevation by any program they run, so
the app gains no privilege by using it. The risk is surprise: a mode changed without the
user knowing. Hence changes only on a click, the readback, Undo, and no fighting with other
programs. Tests do not change the mode of the machine they run on; one opt-in test
(`--ignored`) writes each source's mode as it already is and reads them back.
