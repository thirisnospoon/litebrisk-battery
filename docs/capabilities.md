# What the hardware reports

Which values the app can show depends on the battery's controller and its driver. This page
lists what each tested machine reports, through which interface, and what the app does when
a value is missing. `cargo run -p platform --example probe` prints the same for any machine;
it shows serial numbers only as reported or not.

## Sources

| Value | Interface | When missing |
|---|---|---|
| On AC, charge percent, Windows' time left | `GetSystemPowerStatus` | unknown |
| Designed and full-charge capacity, cycle count, chemistry | `IOCTL_BATTERY_QUERY_INFORMATION`, `BatteryInformation` | unknown; health unknown without a designed capacity |
| Remaining capacity, voltage, rate, power state | `IOCTL_BATTERY_QUERY_STATUS` | unknown, never zero |
| Device name, manufacturer, serial number | `IOCTL_BATTERY_QUERY_INFORMATION`, text levels | not shown |
| Temperature, manufacture date | `IOCTL_BATTERY_QUERY_INFORMATION` | not shown |
| Power schemes and their values | `PowerEnumerate`, `PowerRead*ValueIndex` | the setting is not offered |

WMI (`Win32_Battery`) is not used: on the machine below it leaves the designed capacity
empty, which the battery driver reports.

## Tested machines

### Lenovo 83HU, Ryzen 7 7735HS, Windows 11, 2026-12-09

One battery, BYD L24B3PK2, lithium polymer ("LiP").

| Value | Reported |
|---|---|
| Capacity unit | mWh (absolute) |
| Designed capacity | 60000 mWh |
| Full-charge capacity | 61140 mWh, above the designed capacity |
| Cycle count | yes |
| Voltage | yes |
| Rate | yes, signed |
| Manufacturer, device name, serial number, unique id | yes |
| Temperature | no (the driver rejects the query) |
| Manufacture date | no (the driver rejects the query) |
| Driver's own time estimate | yes |
| Status wait | honoured, with or without a timeout, and cancelled at once. The driver also ends a wait on any change of its own status, inside the band asked for or not: a capacity update (10–150 mWh), a new rate, a change of the charge flags. Those came 1–45 s apart; never sooner than 0.9 s with nothing changed |
| Power schemes | Balanced (active) and one user scheme; all seven settings the profiles use read on AC and on battery |
| Power notifications | AC/DC, percentage, battery saver and active scheme arrive at once after subscribing |
| Waits on a second, overlapped handle | cancel within milliseconds |

Plugged in at 98%, the driver reported AC online, not charging, discharging at 0.6–2.8 W,
and Windows reported not charging. Plugged in at 57% under load, the flags switched between
charging (up to 39 W), discharging (up to 9 W) and neither, every 2–45 s, without the
adapter being touched. The app must show this as "Plugged in, not charging"
and must not treat the discharge rate as the laptop's draw from the wall.

The full-charge capacity is 102% of the designed one: the case where health is shown as
the measured ratio with a note on controller tolerance, not as negative wear.

Power API calls (`PowerReadACValueIndex` and the others) failed about once in twenty test runs
with `RPC_S_INVALID_BINDING` (1702) when other threads were busy; repeating the call
succeeds, so the app repeats it up to three times.

The hibernate timeout on battery reads 2147483647 s in the active scheme. What Windows
shows for that value has not been checked yet.
