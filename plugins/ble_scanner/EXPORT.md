# BLE Scanner - Result Export

The scanner saves every run to a text file on the badge so the results can be
retrieved later. This requires the `vfat` capability (declared in `meta.json`).

## Privacy

The export is a log of the BLE devices around you: their addresses, names,
signal strength and the time window they were seen in. Most of them belong to
other people. The files stay on the badge's FAT partition, are readable over
the serial shell and USB mass storage, and survive a factory reset. Delete
them with the vFAT module or the shell when you no longer need them.

## When it is written

The file is written **when you leave the scanner** (press `N` to go back). The
plugin records the start time when you open it and the end time when you leave,
so the file always reflects one complete scan session.

Nothing is written while scanning - only once, on close - so the flash is not
hammered. If the real-time clock is not set, no file is written (the timestamp
would be meaningless).

## Where it is stored

Files live in the plugin's private vFAT folder:

```
/vfat/data/ble_scanner/<DDMM-HHMM>.txt
```

The name is the local end time, e.g. `0305-2213.txt` for 03 May, 22:13. The
name has no year: a run that ends in the same minute of a later year
overwrites the older file.

The folder keeps at most 20 exports. Before writing a new one, the scanner
deletes the oldest exports so that 20 remain with the new one. Age counts back
from the current time over one year, since the names carry no year. Other
files in the folder are never deleted.

## File format

Plain text, one value per line. A short header gives the scan window
(start / end), then one line per discovered device:

```
Start: 03.05 22:01
End:   03.05 22:13
Devices: 4

AA:BB:CC:DD:EE:FF  -67dBm x42 Eve Energy
11:22:33:44:55:66  -80dBm x7
...
```

Each device line is `MAC  RSSI  xSightings  Name` (the name is empty when the
device never advertised one). Control characters in a name, such as a line
break, are written as `?`, so every device stays on one line.

## How to read it back

Use the **vFAT module** on the badge (`Tools -> Expert -> vFAT`), or the
serial shell:

```
VFAT CD data/ble_scanner
VFAT LIST
VFAT GET 0305-2213.txt
```

In the GUI explorer, open the `data` folder, then `ble_scanner`, and select the
file to view it on screen.
