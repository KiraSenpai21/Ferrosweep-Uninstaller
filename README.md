# Ferrosweep

A fast, thorough program uninstaller for Windows, written in Rust.

Windows' own "Uninstall" button runs a program's uninstaller and stops there.
Most uninstallers leave things behind: settings in `AppData`, caches in
`ProgramData`, registry keys, start-up entries, shortcuts. Ferrosweep runs the
uninstaller, then scans for what is left and removes it — with a backup, so
any removal can be undone.

![Ferrosweep reviewing the leftovers of an uninstalled program](docs/screenshot.png)

Ferrosweep comes as a windowed app (`ferrosweep-gui.exe`) and a
command-line tool (`ferrosweep.exe`) for scripting.

## Features

- **Lists installed programs** from every place Windows records them
  (machine-wide and per-user, 64- and 32-bit).
- **Runs the program's own uninstaller**, silently with `--quiet` where the
  program supports it. MSI "modify" commands are turned into real uninstalls.
- **Finds leftovers** in Program Files, AppData (Roaming, Local, LocalLow),
  ProgramData, the Start menu, desktops and temp folders, and in the registry:
  settings keys, the program's list entry, `App Paths` registrations and
  start-up (`Run`/`RunOnce`) entries.
- **Three scan levels**: `quick` (only certain matches), `standard` (default)
  and `deep` (also loose matches, unselected until you review them).
- **Forced removal** (`force`) cleans up after programs that are already gone
  or whose uninstaller is broken.
- **Everything is backed up** before removal: files are moved into a backup
  folder and registry entries are exported to `.reg` files.
  `ferrosweep restore <id>` puts it all back.
- **Safety rails**: system folders, profile folders and scan roots are never
  removed; shared publisher folders and keys are only removed when they hold
  nothing but this program's data; core keys such as `SOFTWARE\Microsoft` are
  never removed as a whole.
- **Fast**: self-contained executables with no runtime to install; folders
  are scanned in parallel and slow work never freezes the window.

## Using the app

Start `ferrosweep-gui.exe`. Programs installed for all users need
administrator rights: if Ferrosweep was not started as administrator, the
top bar offers **Restart as administrator**.

- **Programs** lists everything installed. Search by name or publisher, sort
  by clicking a column header, and select a program to see its details.
- **Uninstall** (or double-click a program) runs its uninstaller, then shows
  the leftovers it found. Tick what to remove and click **Remove**.
- **Forced uninstall** skips the program's own uninstaller: use it when the
  uninstaller is broken or missing.
- **Scan leftovers only** previews what a program has spread around, without
  changing anything.
- **Clean up a deleted program…** finds the traces of a program that is no
  longer listed, from its name, publisher and install folder.
- **Backups** lists every cleanup; **Restore** undoes one.

To look around the interface without touching your system (on any OS), run
`ferrosweep-gui --demo`: it shows sample programs and changes nothing.

## Command line

Run from an **administrator** terminal to remove programs installed for all
users.

```text
ferrosweep list [FILTER] [--all] [--json]   list installed programs
ferrosweep info <APP>                       details and the uninstall command
ferrosweep scan <APP> [--level deep]        show leftovers, change nothing
ferrosweep uninstall <APP> [--quiet]        uninstall, then clean up leftovers
ferrosweep force <NAME> [--publisher P] [--path DIR]
                                            remove traces of a removed program
ferrosweep backups                          list backups
ferrosweep restore <ID>                     undo a cleanup
ferrosweep delete-backup <ID>               delete a backup for good
```

`<APP>` is the program's name, part of it, or its registry id (shown by
`info`). `uninstall` and `force` also take `--level quick|standard|deep`,
`--dry-run` (show what would be removed) and `--yes` (no questions; removes
high- and medium-confidence items only).

Example (output shortened):

```text
> ferrosweep uninstall "7-Zip"
7-Zip 23.01 (x64) 23.01
by Igor Pavlov
Uninstall 7-Zip 23.01 (x64)? [y/N] y
Running the program's uninstaller: "C:\Program Files\7-Zip\Uninstall.exe"
Uninstaller finished (exit code 0).
Scanning for leftovers (Standard scan)…
Found 2 leftover item(s):

[x]   1. high   folder       12.0 KB  C:\Program Files\7-Zip
            install location
[x]   2. high   reg key               HKCU\SOFTWARE\7-Zip
            settings key named after the app
...
Removed 2 item(s).
A backup was kept. To undo: ferrosweep restore 1765630000-7-zip-23-01-x64
```

Backups live in `%LOCALAPPDATA%\Ferrosweep\backups` (override with the
`FERROSWEEP_BACKUP_DIR` environment variable).

## Building

```bash
cargo build --release
```

This builds `target/release/ferrosweep-gui.exe` (the app) and
`target/release/ferrosweep.exe` (the command-line tool). To build only the
command-line tool, without the GUI dependencies, add `--no-default-features`.
To cross-compile from
Linux, install MinGW (`gcc-mingw-w64-x86-64`) and run:

```bash
rustup target add x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu
```

Tests run on any OS (`cargo test`); CI also runs an end-to-end
uninstall-and-restore test on Windows (`scripts/e2e.ps1`).

## Name and trademarks

Ferrosweep is an independent project. It is not affiliated with, endorsed by
or derived from the code of any commercial uninstaller. Product names
mentioned anywhere in this project belong to their owners.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
