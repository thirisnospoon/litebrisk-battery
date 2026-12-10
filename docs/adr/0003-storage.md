# 0003. One data folder, one SQLite database

Accepted, 2026-12-09.

## Decision

### The folder

Everything the app writes lives in one folder, `%USERPROFILE%\Litebrisk Battery` by
default:

```
Litebrisk Battery\
  history.sqlite3   batteries, samples, events and programs' work, with -wal and -shm
  app.lock          held while the app runs, so one copy uses the folder
  settings.json     written whole and atomically; a file that cannot be read is kept
                    aside as settings.invalid.json and the defaults are used
  logs\             rotated, capped at 5 MB
  reports\          powercfg output made on request
```

The only thing outside it is a one-line file, `%LOCALAPPDATA%\Litebrisk Battery\location`,
holding the folder's path when the user moved it, and the autostart value (ADR 0006). With
a file named `portable` next to the executable, the folder sits next to the executable.

The folder is found in this order: `LITEBRISK_BATTERY_DATA` (a full path, for development
and tests), the `portable` marker, the pointer, then `%USERPROFILE%\Litebrisk Battery`. A
pointer to a folder that is not there stops the app with that message; it never starts over
in a new empty folder, which would split the history in two.

One copy of the app uses a folder at a time: at start it opens `app.lock` with no sharing.
Windows releases it when the process ends, however it ends.

### The database

- `rusqlite` with SQLite bundled, one connection owned by one thread. Readers and the
  collector send jobs to it; nothing else touches the file.
- WAL journal, `synchronous = NORMAL`, `foreign_keys = ON`, 5 s busy timeout. A crash of the
  app loses nothing committed; a power cut can lose the last transactions, never the file.
- Tables are `STRICT`. Times are UTC Unix milliseconds; the local time zone is applied only
  for display.
- `PRAGMA user_version` counts applied migrations; each runs in one transaction with the
  version bump. A database from a newer version is not opened.

### Schema 1

As `crates/store/src/schema/1.sql` creates it, in short:

- `batteries`: one row per physical battery, keyed by a fingerprint (below), with the facts
  that do not change: manufacturer, device name, chemistry, whether its units are relative,
  designed capacity, first and last seen.
- `samples`: one row per battery reading. Power source, charge state, remaining and
  full-charge capacity, rate, voltage, cycle count, and what triggered the reading (start,
  driver wait, poll while visible, resume, power change). Values the driver does not report
  are `NULL`; nothing is filled in. Capacities and rates are mWh and mW, or the battery's
  relative units when `batteries.relative` is set; the two are never mixed in one sum.
  Keyed by `(battery_id, at_ms)`, without a rowid, so a range read for a chart walks one
  index.
- `events`: app start and clean stop, suspend, resume, AC and battery, battery saver,
  battery added and removed, active scheme changed. A start without a stop before it marks
  a crash or power loss; history never bridges such a gap.

Daily health, aggregates and sessions come with the History slice as schema 2.

### What is written, and when

The collector (ADR 0002) writes, per battery:

- while the window is hidden, every reading: these come from driver waits and power
  changes, a few a minute at most on battery;
- while the window is visible, at most one reading every 10 s, plus every change of power
  source or charge state. The live chart keeps the 2 s readings in memory.

Rows are written in batches, one transaction each. A batch is written when it holds 30 s of
readings (checked on the next poll, so no timer is added), before suspend, when the window
hides and at exit. While hidden a reading is written at once, so a crash loses at most one.

That is about 9,000 rows a day with the window always open and a few hundred with it hidden;
a row is about 40 bytes, so a week of raw samples stays under 3 MB.

### Retention

Raw samples are kept 7 days, minute aggregates 90 days, daily health and sessions for good.
Raw rows are deleted only after their aggregates are committed, in the same transaction. The
database is capped at 200 MB; above it the oldest aggregates go first and the Storage view
says so. Retention and aggregates arrive with schema 2; until then raw samples are kept.

### Battery fingerprint

The tag a driver gives a battery changes when it is reinserted, and its index changes with
the order of enumeration, so neither identifies it. The fingerprint is a 64-bit FNV-1a hash
of manufacturer, device name, chemistry, designed capacity, serial number and unique id,
stored as hex. The serial number and unique id themselves are not stored. A new fingerprint
on the same device path is a replaced battery: a new row and a `battery_added` event.

## Why

The history is many small rows appended in time order and read by time range, which is what
SQLite with WAL and a clustered `(battery, time)` key does well, in one file the user can
see, copy and delete. Writing in batches keeps the disk asleep: one transaction a reading
would cost a flush every 2 s while the window is open.

## Rejected

- `%LOCALAPPDATA%\BatteryStudio`, as the spec suggests: hidden from most users; the family
  standard keeps data in a folder the user can see.
- A file per day (CSV or JSON lines): range reads over weeks open many files, there are no
  transactions, and retention becomes file juggling.
- A transaction per reading: a disk flush every 2 s while the window is visible.
- Storing every 2 s reading: 43,000 rows a day for a chart that, over a day, cannot show
  more than one point per screen pixel.
- Storing the serial number to identify a battery: it would sit in a file users may share
  when asking for help. Hashing it is not secrecy, since a serial has few possible values,
  but the hash never leaves the folder: exports and logs use the row id.
- The driver's battery tag as identity: changes on reinsertion and on some resumes.

## Failure modes

- Another copy holds the lock: the second copy says the app is already running and exits.
- The database is damaged or from a newer version: the app shows which file and what to do
  and does not touch it; collection is off until the user moves the file away.
- A migration fails: its transaction rolls back and the database stays at the old version.
- A write fails (disk full, I/O error): the readings stay in memory, up to 600 of them
  (ten minutes of two batteries polled every 2 s), and are written with the next batch;
  beyond that the oldest are dropped, and a `samples_dropped` event with their count is
  written once the disk accepts writes again. The UI says that history is not being saved.
- The database refuses a row (a constraint fails): writing it again would fail again, so
  the batch is dropped and counted the same way.
- The system clock jumps: rows keep the wall-clock time they were read at. Durations inside
  one run of the app come from the monotonic clock; a backwards jump never produces a
  negative interval, because the History code treats a step back as a gap.

## Threat model

Inputs to the database are numbers and short strings from the battery driver, bounded by the
platform crate, and always passed as bound parameters. The database holds no user content;
the fingerprint is the only thing derived from a hardware identifier and it is not exported
or logged.
