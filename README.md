# Ferrosweep

A fast, thorough program uninstaller for Windows, written in Rust.

Windows' own "Uninstall" button runs a program's uninstaller and stops there.
Most uninstallers leave things behind: settings in `AppData`, caches in
`ProgramData`, registry keys, start-up entries, shortcuts. Ferrosweep runs the
uninstaller, then scans for what is left and removes it — with a backup, so
any removal can be undone.

It handles desktop programs and **Microsoft Store apps**, and also has a
**Startup manager** (with recommendations of what can stop starting with
Windows), a **Disk** tab (see what fills your drive, and clear out temporary
files and caches in one click) and a **Tweaks** page (Windows settings for
speed and privacy, each undoable).

![Ferrosweep reviewing the leftovers of an uninstalled program](docs/screenshot.png)

Ferrosweep is a single program, `ferrosweep.exe`: double-click it to open
the app, or give it a command in a terminal (`ferrosweep uninstall …`) for
scripting.

## Installing

Each release has two ways to get it:

- **`Ferrosweep-Setup-<version>.exe`** installs Ferrosweep into
  `Program Files`, adds it to the Start menu (and, if you like, the desktop)
  and to Windows' list of installed programs, with an uninstaller. Running a
  newer setup over it upgrades it in place. Silent install:
  `Ferrosweep-Setup-<version>.exe /S` (add `/D=C:\Some\Folder` last to choose
  the folder).
- **`ferrosweep.exe`** on its own is the portable version: put it anywhere and
  run it, nothing is installed.

Both are the same program. Settings live in `%APPDATA%\Ferrosweep`, backups
in `%LOCALAPPDATA%\Ferrosweep\backups`; uninstalling keeps your backups
unless you tick the box to delete them.

## Features

- **Lists installed programs** from every place Windows records them
  (machine-wide and per-user, 64- and 32-bit), and **Microsoft Store apps**,
  each with its own icon.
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
  menu handlers**, **Windows services**, **scheduled tasks** and **firewall
  rules**.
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
- **Startup manager**: everything that starts with Windows — registry
  `Run`/`RunOnce` entries, Startup folders, log-on and boot scheduled tasks
  and third-party services. Switch entries off and on (using the same switch
  as Task Manager's Startup tab) or remove them; entries whose program is
  missing are flagged.
- **Disk usage**: scan a drive to see which folders and files take the most
  space, as a sortable list and a treemap. Move what you don't need to the
  Recycle Bin.
- **Quick cleaner**: temporary files, crash dumps, thumbnail and shader
  caches, Windows Update downloads, browser caches and the Recycle Bin, with
  sizes shown before anything is deleted.
- **Startup recommendations**: entries that usually don't need to start with
  Windows (updaters, game launchers, chat apps, helpers, programs that are
  gone) are pointed out with a reason; switch them off in one click and
  **Revert** turns them back on. Security, driver, sync, VPN and input tools
  are never suggested.
- **Tweaks**: well-known Windows settings that make a PC quicker or more
  private (start-up delay, menus, background apps, Game Bar recording,
  visual effects, power plan, advertising ID, suggestions, web results in
  Start, telemetry, file extensions and more). Each saves the exact settings
  it changes first, and **Undo** puts them back.
- **Settings** that are remembered: theme (light, dark or as Windows), default
  scan level, silent uninstall, restore point, what the list shows, and the
  backup folder.
- **Export** the program list to a spreadsheet (CSV).
- **Fast**: self-contained executables with no runtime to install; folders
  are scanned in parallel and slow work never freezes the window.

## Using the app

Start `ferrosweep.exe`. Programs installed for all users need
administrator rights: if Ferrosweep was not started as administrator, the
top bar offers **Restart as administrator**.

- **Programs** lists everything installed, each with its own icon; Store apps
  are tagged **Store**. Search by name or publisher (**Ctrl+F**), choose what
  to show (all, desktop programs or Store apps), sort by clicking a column
  header, and select a program to see its details. **Delete** uninstalls the
  selected program, **F5** refreshes. **Export list…** saves the list as a
  spreadsheet in your Documents folder.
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
- **Startup** lists everything that starts with Windows. Untick an entry to
  stop it starting (it stays installed); **Remove** deletes it after a
  backup. "Program missing" marks entries left behind by removed programs.
  **Recommendations** above the list point out entries that usually don't
  need to start with Windows, with the reason; **Switch off** one or all of
  them, and **Revert** turns them back on.
- **Disk → Disk usage**: pick a drive and click **Scan**. The list shows the
  biggest folders and files first; the map on the right shows the same as
  rectangles sized by space used (several levels deep, files coloured by
  type). Click a folder in the map, or double-click it in the list, to look
  inside; the path above takes you back. Select an item to show it in
  Explorer or move it to the Recycle Bin.
- **Disk → Quick cleaner** measures each kind of junk. The safe ones are
  ticked; browser caches, Windows Update downloads and the Recycle Bin are
  yours to tick. **Clean** deletes the ticked ones after a confirmation.
- **Tweaks** lists the Windows tweaks by kind (performance, privacy,
  Explorer), each with what it does, its trade-off, whether it is applied
  and when it takes effect. **Apply** one, and **Undo** (or **Undo all**)
  puts the previous settings back. Tweaks marked "needs administrator"
  change settings for the whole PC.
- **Backups** lists every cleanup; **Restore** undoes one.
- **Settings** holds the remembered preferences and the backup folder.

To look around the interface without touching your system (on any OS), run
`ferrosweep --demo`: it shows sample programs and changes nothing.

## Command line

The same `ferrosweep.exe` works in a terminal when you give it a command.
Run it from an **administrator** terminal to remove programs installed for
all users.

Because the same file is also a windowed app, Windows treats it as one: in
`cmd` the prompt comes back straight away and the output follows it, and
questions such as `[y/N]` can't be answered reliably. For scripts and
anything that asks, use `--yes` (or `--dry-run` to only look), or run it as
`start /wait ferrosweep …` in `cmd`. In PowerShell, capture the output
(`ferrosweep list | Out-String`) to make PowerShell wait for it.

```text
ferrosweep list [FILTER] [--all] [--json]   list installed programs
ferrosweep info <APP>                       details and the uninstall command
ferrosweep scan <APP> [--level deep]        show leftovers, change nothing
ferrosweep uninstall <APP>... [--quiet]     uninstall one or more programs,
                                            then clean up their leftovers
ferrosweep pick                             click a window to pick the program
ferrosweep force <NAME> [--publisher P] [--path DIR]
                                            remove traces of a removed program
ferrosweep startup [list|disable|enable|remove <NAME>]
                                            manage what starts with Windows
ferrosweep startup recommend|apply-recommended|revert
                                            what needn't start with Windows
ferrosweep tweaks [list|apply <ID>|undo <ID>|undo-all]
                                            Windows tweaks, each undoable
ferrosweep list --csv                       the program list for a spreadsheet
ferrosweep disk [PATH] [--depth N]          show what takes up space
ferrosweep clean [--only IDS] [--all] [--dry-run]
                                            delete temporary files and caches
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
     folder. These are stopped and removed through Windows' `sc.exe`;
   - **scheduled tasks** (the task definitions under `System32\Tasks`;
     Windows' own are skipped) that run a program from its folder. Removed
     with `schtasks`;
   - **Windows Firewall rules** for programs in its folder. Removed through
     Windows Firewall itself, so they stop applying at once.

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
   are exported to `.reg` files with Windows' `reg.exe`, a single registry
   value is saved on its own (so restoring it leaves the rest of its key
   alone), and scheduled tasks are saved as their XML definitions. The
   backup's `manifest.json` records where everything came from, so
   **Restore** can put it back. (Restored services and firewall rules are
   back in the registry straight away; Windows uses them again after a
   restart.)

Safety rules apply throughout: drive roots, Windows and profile folders and
the scanned folders themselves are never removed; shared keys such as
`SOFTWARE\Microsoft` are never removed as a whole; and a publisher's folder or
key is only removed if nothing of another program is in it.

**Pick a window** asks Windows which process owns the window under your
click, reads that process's program file, and finds the installed program it
belongs to: first by install folder (the most specific one wins), then by the
names of the folders the file is in, then by the file's own name.

**The Startup manager** reads the places Windows starts programs from. For
registry and Startup-folder entries, switching one off writes the same flag
Task Manager's Startup tab uses (under `Explorer\StartupApproved`), so the two
always agree and nothing is deleted. Tasks are switched with `schtasks`,
services with `sc config` (automatic or disabled). Removing an entry backs it
up first, like any other removal.

**Disk usage** walks the drive in parallel. It does not follow links or
junctions, so nothing is counted twice. To keep memory low on drives with
millions of files, each folder keeps its 100 largest files and groups the
rest. The map uses the squarified treemap layout: every rectangle's area is
proportional to its size, and shapes are kept close to square so they are
easy to compare. Deleting from here goes through the Recycle Bin.

**The quick cleaner** only touches places that hold disposable data. In temp
folders it only deletes files untouched for a day, so nothing a running
program is using goes. Files that are open are skipped, not forced, and the
folders themselves are kept. These deletions are permanent (that is what
frees the space), which is why everything is measured and confirmed first.

![The Disk tab: a scanned drive as a list and a treemap](docs/disk.png)

**Microsoft Store apps** are listed through Windows' own package manager
(frameworks and language packs are left out; Windows' own packages count as
system components). They are removed the way the Settings app does it
(`Remove-AppxPackage`), and their data folder under
`%LOCALAPPDATA%\Packages` is offered as a leftover if Windows leaves it. The
`WindowsApps` folder where Windows keeps them, and everything in it, is never
touched.

**Tweaks** each change a few registry values (or, for the power plan, the
active plan). Before applying one, Ferrosweep saves the exact previous value
of each (or notes that it didn't exist) in `%APPDATA%\Ferrosweep\tweaks.json`;
**Undo** writes those back (and deletes values that didn't exist before).
A tweak that was already set outside Ferrosweep shows as such and can't be
"undone", because there is nothing known to go back to.

**Startup recommendations** come from a list of kinds of programs that rarely
need to start with Windows, checked against each entry's name and command,
with a stricter list of programs that are never suggested. Switching off
works like unticking (Task Manager's switch), and the entries switched off
are remembered in `%APPDATA%\Ferrosweep`, so **Revert** turns exactly those
back on.

![The Tweaks page](docs/tweaks.png)

## Building

```bash
cargo build --release
```

This builds `target/release/ferrosweep.exe`. To build only the
command-line tool, without the GUI dependencies, add `--no-default-features`
(the result is then a regular console program).
To cross-compile from
Linux, install MinGW (`gcc-mingw-w64-x86-64`) and run:

```bash
rustup target add x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu
```

The installer is built with NSIS 3 from `installer/ferrosweep.nsi`:
`scripts/build-installer.ps1 -Exe target\release\ferrosweep.exe -Out Ferrosweep-Setup.exe`
(it installs NSIS with Chocolatey if needed).

Tests run on any OS (`cargo test`); CI also runs an end-to-end test on
Windows (`scripts/e2e.ps1`: batch uninstall and restore, Store apps,
startup, tweaks, disk and cleaner) and an install-and-uninstall test of the
setup (`scripts/e2e-installer.ps1`).

The icon is drawn by `scripts/make_icon.py` (needs Pillow).

## Name and trademarks

Ferrosweep is an independent project. It is not affiliated with, endorsed by
or derived from the code of any commercial uninstaller. Product names
mentioned anywhere in this project belong to their owners.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
