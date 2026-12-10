# Changelog

All notable changes are listed here. The project follows
[Semantic Versioning](https://semver.org/).

## Unreleased

Nothing released yet. In development:

- Overview shows the charge in percent and Wh, whether the battery is charging, the power
  going in or out in watts and the power source, with a battery gauge and
  a chart of the charge over the last 24 hours. Time plugged in is shaded; gaps in the
  readings, such as sleep, are left as gaps.
- Overview sets the Windows 11 power mode for plugged in and on battery separately, and
  marks the one in use. The mode is read back after a change, and Undo puts the previous
  one back. When the active plan has no power mode, it is shown without the switch, with
  a link to Settings.
- On Lenovo IdeaPad, Yoga and Slim laptops, Overview shows and sets the mode Fn+Q
  switches (Intelligent cooling, Battery saving, Extreme performance), for keyboards
  without an Fn key. Other laptops do not show it.
- Overview turns battery saver on whenever the laptop runs on battery, and off again. Off
  puts back the level at which it used to turn on by itself.
- Health shows the battery's health against its design capacity, as a number and a bar,
  wear, charge cycles, chemistry and manufacturer. A battery that reports more than its
  design capacity shows 100%.
- History lists the programs that did the work while the laptop ran on battery, over the
  last 24 hours, 7 days or 30 days, and the programs keeping it busy right now. Programs
  are measured once a minute, only on battery; the records are kept for 30 days.
- A notification area icon shows the charge. Closing the window keeps the app running
  there; Exit in the icon's menu ends it. Settings (Ctrl+,) can turn that off.
- A setup, `litebrisk-battery-<version>-setup.exe`, installs the app for the current user
  in `%LOCALAPPDATA%\Programs\Litebrisk Battery` without administrator rights, with a
  Start menu shortcut (and a desktop one if chosen) and an entry in Installed apps with
  Modify and Uninstall. Running a newer setup updates the install in place. Uninstalling
  keeps the data folder unless you choose to delete it, and says where it is.
- Settings has Check for updates, off by default. When on, the app asks GitHub once a day
  for the latest release and shows a line when a newer one is out, with What's new,
  Later and Download. The download shows its progress and can be cancelled; the setup is
  checked against the project's signature before Install and restart runs it.
- A notification when a program keeps the laptop busy on battery for 5 minutes, at most
  once every 3 hours for each program. "Don't notify" in History silences one program;
  Settings turns them all off.
- Settings are kept in `settings.json` in the data folder. A file that cannot be read is
  kept aside as `settings.invalid.json`, and the defaults are used.
- Battery readings are kept in `history.sqlite3` in the data folder; problems go to
  `logs\app.log`, which is capped at about 3 MB.
