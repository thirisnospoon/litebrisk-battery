# 0004. Which apps use the battery

Accepted, 2026-12-10.

## Decision

While the computer runs on battery, the collector records how much processor and graphics
time each program used, and the window shows each program's share of that work. A program
that keeps the processor or graphics busy for several minutes on battery raises a
notification.

### What is measured

- **When.** Once a minute, only on battery power and only while the computer is awake. On
  AC nothing is read. The minute comes from the collector's own battery timeout on DC
  ([0002](0002-collection.md)), so this adds no wakeups of its own.
- **Processor time.** The kernel and user time of every process (`CreateToolhelp32Snapshot`,
  `GetProcessTimes` with `PROCESS_QUERY_LIMITED_INFORMATION`). Processes that refuse even
  that (a few protected system ones) are counted together as "Protected system processes".
- **Graphics time.** The running time of each process's GPU engines, from the
  `\GPU Engine(*)\Running Time` performance counters (PDH), the source Task Manager uses.
  When the counters are missing or fail, graphics time is unknown, not zero.
- **Who.** Processes are grouped by executable file name (`chrome.exe`), never by path or
  command line, which can hold user names and document names.

Each minute becomes rows `(minute, program, CPU ms, GPU ms)`: the 20 programs with the most
work and one row for the rest. Rows are kept 30 days, then deleted.

### What is shown

Programs ranked by their share of processor and graphics work while on battery, over the
current battery session, today and 7 days, next to how much battery was used in the same
time. The share is labelled as a share of work, not of energy: the screen, the radios and
idle power are not caused by any one program, and a per-program watt figure would be a
guess dressed as a measurement.

### Notifications

A program is worth a notification when, on battery, it keeps on average at least one
processor core busy (or the GPU 30% busy) for 5 minutes in a row. The notification names
the program, how long, and how many cores it kept busy. At most one per program per 3
hours, remembered in the database so a restart does not repeat one; "Don't notify" next to
the program in History adds it to a list kept there too. Notifications are on by default
and can be turned off in Settings. The app never ends, suspends or
throttles another program: it tells, the user decides.

## Alternatives rejected

- **Windows' own per-app battery figures (SRUM).** Exact, the same as in Settings, but
  readable only as administrator (`powercfg /srumutil` or the locked `SRUDB.dat`), and the
  format is not documented. The app runs without elevation. It links to the Windows page
  instead.
- **Sampling every few seconds.** Finer, but it would wake the laptop on battery 30 times
  more often for a ranking that a minute's total gives as well.
- **Energy per program from a power model.** Needs per-machine calibration the app cannot
  do honestly on unknown hardware.

## Failure modes

- A process starts and ends between two readings: its time is not seen. Short-lived work
  is undercounted; the ranking is about sustained use, where this does not matter.
- PIDs are reused: times are matched by PID and process creation time, so a new process
  with an old PID starts from zero.
- A process's counters go backwards or jump beyond the minute (a clock change, a counter
  reset): that interval is dropped for that process.
- Thousands of processes: the reading is bounded (4,096 processes, 20 kept rows a minute).

## Threat model

The list of programs someone runs is personal. It stays in `history.sqlite3` in the data
folder, holds no paths, arguments, window titles or document names, is deleted after 30
days, can be cleared from Storage, and is never part of an export or a bug report. Program
names are untrusted text: shown, never executed, cut to 64 characters.
