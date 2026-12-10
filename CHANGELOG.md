# Changelog

All notable changes are listed here. The project follows
[Semantic Versioning](https://semver.org/).

## Unreleased

Nothing released yet. In development:

- Overview shows the charge in percent and Wh, whether the battery is charging, the power
  going in or out in watts, the power source and battery saver.
- Health shows the battery's health against its design capacity, wear, charge cycles,
  chemistry and manufacturer.
- Battery readings are kept in `history.sqlite3` in the data folder; problems go to
  `logspp.log`, which is capped at about 3 MB.
