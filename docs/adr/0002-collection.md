# 0002. Collecting battery readings

Accepted, 2026-12-09.

## Decision

The collector runs inside the app's process, on its own threads. It reads the battery in
three ways and uses the cheapest that answers the question at hand:

- **A driver wait per battery.** A thread asks the battery driver for its status with
  `IOCTL_BATTERY_QUERY_STATUS` and a `BATTERY_WAIT_STATUS`: return when the power state
  changes, when the remaining capacity leaves a band around its current value, or when a
  timeout passes. The thread sleeps in the kernel in between. The band is the reporting
  granularity of the battery: 0.5% of its full charge. On battery power the wait times out
  after 60 s; on AC it has no timeout, so a laptop on AC with a full battery is not woken
  at all. The driver on the reference laptop accepts a wait without a timeout and ends it
  at once when it is cancelled.
- **Power notifications.** `PowerSettingRegisterNotification` and
  `PowerRegisterSuspendResumeNotification` with `DEVICE_NOTIFY_CALLBACK` report AC/DC
  changes, the battery percentage, battery saver, the active scheme, suspend and resume.
  They need no window and no message loop.
- **Polling while the window is visible.** Every 2 s by default (5 s as a setting), so the
  numbers on screen move. Polling stops when the window is hidden or minimized.

The window does not close to the tray: GPUI ends the app when its last window closes, so
"close to tray" hides the window and keeps it. A hidden GPUI window draws nothing and does
not wake (see [budget.md](../budget.md)).

Each reading becomes a sample with its source and quality. The UI gets an immutable
snapshot over a bounded channel and redraws at most once per new snapshot. Samples are
written in batches ([0003](0003-storage.md)).

## Why

The app exists to save battery, so the collector must cost close to nothing when nobody
looks. A fixed polling interval either wastes wakeups on AC or misses changes on battery.
The driver already knows when the capacity moves, and on the reference laptop it honours
the wait: a wait returned after 54 s, the moment the remaining capacity dropped by 30 mWh
([capabilities.md](../capabilities.md)).

## Rejected

- A Windows service: needs admin to install, runs when the user did not start the app and
  is a second process to secure. Reconsidered only if per-user collection proves
  insufficient.
- Polling only: wakes the CPU on a timer whether anything changed or not.
- WMI events (`Win32_Battery`, `BatteryStatus`): go through the WMI service, are slower and
  on the reference laptop leave fields empty that the driver reports.
- `Windows.Devices.Power.Battery.ReportUpdated` (WinRT): aggregate values only and a WinRT
  activation layer for what two IOCTLs and two callbacks already give.
- Window-based `RegisterPowerSettingNotification`: needs a window and a message loop thread
  for what callbacks deliver without either.
- Closing the GPUI window for tray mode: GPUI quits on the last window close. Patching that
  would free the window's memory (18–30 MB), which is not worth a patch to share across
  products while the budget holds.

## Failure modes

- The driver ignores the wait and returns at once. A loop around it would spin. A wait that
  returns within a second with the status exactly as before counts as a strike; after three
  in a row the battery is read by a 60 s timer instead. Drivers also end waits early on any
  change of their own status (the reference laptop's does, every 1–45 s while charging);
  such a return is not a strike and is not recorded unless the band or the state was left,
  and the next wait keeps the band around the last recorded reading.
- The battery is removed or replaced: the wait fails with a stale tag and the batteries are
  listed again. A battery with a known fingerprint continues its history; a new fingerprint
  is a new battery ([0003](0003-storage.md)).
- Suspend: callbacks report it before the machine sleeps. Waits are cancelled and the
  history gets a boundary; nothing is integrated across sleep. On resume the batteries are
  enumerated again.
- Exit or pause: a wait in progress is cancelled. Waits use overlapped I/O; cancelling sets
  an event, the thread calls `CancelIoEx` and then waits for the request to finish before
  its buffers go away.
- Access denied or no battery device: the app falls back to `GetSystemPowerStatus` and says
  which values are missing.
- A callback arrives while the collector shuts down: unregistering returns only after
  running callbacks finish, and the callback's context is freed after that.

## Threat model

The collector reads; it changes nothing. Inputs are device paths from SetupAPI and fixed-size
structures from the battery driver and the power manager, bounded before use. No user input
reaches these calls, nothing runs elevated, and nothing touches the network.
