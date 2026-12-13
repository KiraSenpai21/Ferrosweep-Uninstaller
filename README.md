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
- **Runs the program's own uninstaller**, silently where the program
  supports it. MSI "modify" commands are turned into real uninstalls.
- **Creates a System Restore point first** (on by default), so Windows can be
  rolled back if a program's uninstaller breaks something.
- **Batch uninstall**: tick several programs (or name several on the command
  line); their uninstallers run one after another and all their leftovers are
  reviewed in one list.
- **Pick a window**: click any window of a program to find it in the list,
  handy when you don't know a program's installed name.
- **Finds leftovers** in Program Files, AppData (Roaming, Local, LocalLow),
  ProgramData, the Start menu, desktops and temp folders, and in the registry:
  settings keys, the program's list entry, `App Paths` registrations,
  start-up (`Run`/`RunOnce`) entries, **file associations** (file types,
  "Open with" entries, extension links), **COM components and right-click
  menu handlers**, and **Windows services**.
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
- **Several at once**: tick the boxes beside several programs, then click
  **Uninstall N ticked**.
- **Pick a window…** finds a program by clicking one of its windows:
  Ferrosweep minimizes, you click the program's window, and Ferrosweep comes
  back with that program selected. Esc cancels.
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
ferrosweep uninstall <APP>... [--quiet]     uninstall one or more programs,
                                            then clean up their leftovers
ferrosweep pick                             click a window to pick the program
ferrosweep force <NAME> [--publisher P] [--path DIR]
                                            remove traces of a removed program
ferrosweep backups                          list backups
ferrosweep restore <ID>                     undo a cleanup
ferrosweep delete-backup <ID>               delete a backup for good
```

`<APP>` is the program's name, part of it, or its registry id (shown by
`info`). `uninstall`, `pick` and `force` also take
`--level quick|standard|deep`, `--dry-run` (show what would be removed) and
`--yes` (no questions; removes high- and medium-confidence items only).
`uninstall` and `pick` create a System Restore point unless you pass
`--no-restore-point`.

Illustrative example, with a made-up program (output shortened):

```text
> ferrosweep uninstall widgetron
Widgetron 2.1 (x64) 2.1.0 by Acme Inc.
Uninstall Widgetron 2.1 (x64)? [y/N] y
Creating a System Restore point (this can take a minute)…
Restore point created.
Running the uninstaller of Widgetron 2.1 (x64): "C:\Program Files\Widgetron\unins000.exe"
Uninstaller finished (exit code 0).
Scanning for leftovers (Standard scan)…
Found 3 leftover item(s):

[x]   1. high   folder       18.0 MB  C:\Users\you\AppData\Roaming\Widgetron
            name matches the app (exact)
[x]   2. high   reg key               HKCU\SOFTWARE\Acme Inc.\Widgetron
            app key inside the publisher's key
[x]   3. high   reg value             HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\Run  [value: WidgetronTray]
            starts the app when Windows starts
...
Removed 3 item(s).
A backup was kept. To undo: ferrosweep restore 1765630000-widgetron-2-1-x64
```

Backups live in `%LOCALAPPDATA%\Ferrosweep\backups` (override with the
`FERROSWEEP_BACKUP_DIR` environment variable).

## How it works

An uninstall goes through these steps:

1. **Finding programs.** Windows keeps a list of installed programs in the
   registry, under `...\CurrentVersion\Uninstall` (per machine and per user,
   for 64- and 32-bit programs). Each entry holds the program's name,
   publisher, install folder and uninstall command. Ferrosweep reads all four
   places. System components and updates are hidden unless you ask for them.
2. **Restore point.** Before any uninstaller runs, Ferrosweep asks Windows for
   a System Restore point (the same mechanism Windows Update uses). This needs
   administrator rights and System Protection turned on. Windows makes at most
   one every 24 hours by default; if one was made recently, it keeps that one.
3. **The program's own uninstaller.** Ferrosweep runs the uninstall command
   the program registered and waits. Many uninstallers start a copy of
   themselves and exit straight away, so Ferrosweep also waits for the
   program to disappear from the list. If it is still listed (for example,
   you cancelled the uninstaller), its leftovers are left alone unless you
   say otherwise.
4. **Leftover scan.** Ferrosweep looks in the places programs usually leave
   things: Program Files, AppData (Roaming, Local, LocalLow), ProgramData, the
   Start menu, desktops, temp folders, and in the registry under `SOFTWARE`
   (both 64- and 32-bit views), start-up entries and executable registrations.
   It also checks:
   - **file associations** under `SOFTWARE\Classes` (the two halves of
     `HKEY_CLASSES_ROOT`): file types whose open command or icon is in the
     program's folder, the extensions that point to them (only the link is
     removed, never the extension itself, so `.txt` and friends stay intact)
     and "Open with" entries;
   - **COM components** whose code is in the program's folder, and the
     right-click menu, drag-and-drop and property-sheet handlers and
     approved shell extensions that load them;
   - **Windows services and drivers** that run a file from the program's
     folder. These are stopped and removed through Windows' `sc.exe`.

   It compares what it finds against the program's name, its publisher and
   its install folder, and grades each match:
   - **high**: the install folder itself, or something named exactly after
     the program, or a start-up entry that runs a file from its folder;
   - **medium**: a publisher folder that holds nothing but this program, temp
     folders, close name matches, and file types, menu handlers or services
     named after the program whose program file is gone;
   - **low**: something that only shares one distinctive word with the
     program's name. These start unticked.
5. **Review.** You see everything found and choose what goes.
6. **Backup, then removal.** Each chosen item is backed up before it is
   removed: files and folders are moved into a backup folder, registry keys
   and values are exported to `.reg` files with Windows' `reg.exe`. The
   backup's `manifest.json` records where everything came from, so
   **Restore** can put it back. (A restored service is back in the registry
   straight away; Windows starts using it again after a restart.)

Safety rules apply throughout: drive roots, Windows and profile folders and
the scanned folders themselves are never removed; shared keys such as
`SOFTWARE\Microsoft` are never removed as a whole; and a publisher's folder or
key is only removed if nothing of another program is in it.

**Pick a window** asks Windows which process owns the window under your
click, reads that process's program file, and finds the installed program it
belongs to: first by install folder (the most specific one wins), then by the
names of the folders the file is in, then by the file's own name.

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

Tests run on any OS (`cargo test`); CI also runs an end-to-end batch
uninstall-and-restore test on Windows (`scripts/e2e.ps1`).

The icon is drawn by `scripts/make_icon.py` (needs Pillow).

## Name and trademarks

Ferrosweep is an independent project. It is not affiliated with, endorsed by
or derived from the code of any commercial uninstaller. Product names
mentioned anywhere in this project belong to their owners.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
