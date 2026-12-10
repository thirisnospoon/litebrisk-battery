# 0007. Turning battery saver on and off

Accepted, 2026-12-10.

## Decision

Overview has a switch for battery saver (energy saver on Windows 11 24H2). Windows has no
documented call that turns it on or off, and the quick setting uses a private one. What it
does have is the level at which battery saver turns on by itself, a setting of the active
power plan (`ESBATTTHRESHOLD` in the energy saver group, on battery). The switch uses it:

- **On** writes 100%: battery saver is on whenever the laptop runs on battery. The level it
  had before is kept in `settings.json`.
- **Off** writes the kept level back, or 20%, the Windows default, when none is kept or the
  kept one is 100%.
- The write goes through `PowerWriteDCValueIndex` on the active plan, followed by
  `PowerSetActiveScheme` with the same plan so Windows applies it at once, then a readback.
  Both work without administrator rights.

The page says what the switch does in plain words: on means on whenever the laptop runs on
battery; plugged in, Windows keeps battery saver off. The current state next to it comes
from `GetSystemPowerStatus`, so a battery saver turned on from the quick settings shows as
on, and the switch shows the level.

## Alternatives rejected

- **The private call behind the quick setting.** Not exported under a stable name, not
  documented, and a change of build would break it silently.
- **Only a link to Settings.** The user asked to switch it from the app, and the plan
  setting is the documented way.
- **A copy of the power plan with the level changed.** Switching plans hides the power mode
  on custom plans and is what Profiles will do, with its own decision.

## Failure modes

- The write fails (a policy, a locked plan): the readback shows the old level and the page
  says the change did not hold.
- Another program or the user changes the level later: the page shows the level it reads;
  the kept level is used only when the switch is turned off.
- The active plan changes between on and off: off writes the kept level to the plan active
  then. The level is the same setting in every plan, so this is the plan the user is on.
- `settings.json` cannot be saved: off falls back to 20%.

## Threat model

The level is the user's own setting in their own plan, writable by any program they run,
so the app gains no privilege. The risk is a changed plan the user did not expect. Hence
writes only on a click, the readback, the kept level, and a note that says what changed.
Tests read the level only; one opt-in test (`--ignored`) writes the level it read and reads
it back.
