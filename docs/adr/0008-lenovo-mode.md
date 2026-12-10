# 0008. The Lenovo performance mode

Accepted, 2026-12-10.

## Decision

On Lenovo IdeaPad, Yoga and Slim laptops, Overview shows the mode Fn+Q switches
(Intelligent cooling, Battery saving, Extreme performance) and lets the user pick one. The
row is there only when the machine has what it needs; other laptops never see it.

The mode lives in the firmware's Dynamic Thermal Control (DYTC). Windows has no interface
for it. Lenovo's energy driver, which ships with these laptops ("Lenovo ACPI-Compliant
Virtual Power Controller"), passes DYTC commands from programs to the firmware:

- The device `\\.\EnergyDrv`, opened for read and write, takes IOCTL `0x8310213C` with a
  4-byte command and returns a 4-byte result. It needs no administrator rights.
- Command 3 returns the DYTC capabilities. The row is offered only when the result is
  valid (bit 0) and lists function 11, the mode function (bit 27).
- Command 2 returns the current state: bit 0 valid, bits 8-11 the active function, bits
  12-15 its value. Function 0 is the default, Intelligent cooling; function 11 with 3 is
  Battery saving, with 2 Extreme performance. Anything else (another function active, a
  value not listed) shows as unknown and is not changed.
- Setting: `0x0013B001` (function 11, value 3, on) for Battery saving, `0x0012B001` (value
  2) for Extreme performance, and the reset command `0x1FF` for Intelligent cooling.
- After a change the state is read back with command 2; the page shows what it reads.

The values were taken from the Linux ideapad driver's description of DYTC and the MIT
licensed LenoMode, and checked on an IdeaPad Slim 5 16ARP10 (83HU): each press of Fn+Q
gave the GET results above, and setting each mode through the driver gave the same
results without administrator rights.

The product's spec rules out writes to the embedded controller, ACPI or firmware. The
owner asked for this switch for keyboards without Fn; this decision is the agreed
exception, limited to the three commands above. Nothing else is sent to the driver.

Lenovo's ITS service keeps its own idea of the mode in the registry
(`HKLM\SYSTEM\CurrentControlSet\Services\LITSSVC\LNBITS\IC\MMC`, `CurrentSetting`) and
writes it when Fn+Q is pressed. A change through the driver does not update it. The app
reads the firmware's state, not the service's, and watches the service's key only as a
signal to read again.

## Alternatives rejected

- **Only showing the mode, changed with Fn+Q.** The owner uses an external keyboard
  without Fn.
- **Lenovo's WMI classes.** They need administrator rights on this model, and the class
  with the mode (`LENOVO_GAMEZONE_DATA`) has no mode methods on IdeaPads.
- **Writing the ITS service's registry value.** Needs administrator rights, and whether
  the service acts on it is unknown.
- **Our own driver for ACPI.** Out of the question for a tool that must stay light and
  trustworthy.

## Failure modes

- The driver is missing, refuses to open, or lacks function 11: no row.
- The state reads as something other than the three modes: shown as unknown, not changed.
- Lenovo Vantage or the ITS service sets its own mode later (Vantage is known to switch
  the mode back): the page shows the firmware's state as it reads it and says that
  Lenovo's software may change it; we do not fight it.
- The next Fn+Q steps from the service's idea of the mode, not ours: the user sees the
  next mode in Lenovo's order from there.
- The driver call blocks: it runs on a background thread; the window does not wait for it.

## Threat model

The driver is opened by any program the user runs; the app gains no privilege. The risk is
sending the firmware something it should not get, so the app sends only the three
documented-by-use commands and the two reads, on a click, and only after the capability
check. Tests read only; one opt-in test (`--ignored`) sets the mode already active and
reads it back.
