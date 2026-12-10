# Changelog

All notable changes are listed here. The project follows
[Semantic Versioning](https://semver.org/).

## Unreleased

Nothing released yet. In development:

- Overview shows the charge in percent and Wh, whether the battery is charging, the power
  going in or out in watts, the power source and battery saver, with a battery gauge and
  a chart of the charge over the last 24 hours. Time plugged in is shaded; gaps in the
  readings, such as sleep, are left as gaps.
- Overview shows the Windows 11 power mode for the power source in use and switches it.
  The mode is read back after a change, and Undo puts the previous one back. When the
  active plan has no power mode, it is shown without the switch, with a link to Settings.
- Health shows the battery's health against its design capacity, as a number and a bar,
  wear, charge cycles, chemistry and manufacturer.
- History lists the programs that did the work while the laptop ran on battery, over the
  last 24 hours, 7 days or 30 days, and the programs keeping it busy right now. Programs
  are measured once a minute, only on battery; the records are kept for 30 days.
- A notification area icon shows the charge. Closing the window keeps the app running
  there; Exit in the icon's menu ends it. Settings (Ctrl+,) can turn that off.
- A notification when a program keeps the laptop busy on battery for 5 minutes, at most
  once every 3 hours for each program. "Don't notify" in History silences one program;
  Settings turns them all off.
- Settings are kept in `settings.json` in the data folder. A file that cannot be read is
  kept aside as `settings.invalid.json`, and the defaults are used.
- Battery readings are kept in `history.sqlite3` in the data folder; problems go to
  `logs\app.log`, which is capped at about 3 MB.
