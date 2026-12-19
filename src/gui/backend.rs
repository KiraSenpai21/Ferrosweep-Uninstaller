//! What the GUI talks to: the real system, or a demo with sample data
//! (`ferrosweep --demo`) for trying the interface anywhere.

use anyhow::{bail, Context, Result};
use ferrosweep::backup::{self, Entry, Manifest, Report};
use ferrosweep::model::{
    Confidence, Hive, Icon, InstalledApp, Leftover, RegPath, RestorePoint, ScanLevel, StorePackage,
    Target,
};
use ferrosweep::{cleaner, cmdline, disk, ops, platform, startup, tweaks};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Result of running a program's own uninstaller.
pub struct UninstallOutcome {
    /// The command that was run, if the program registered one.
    pub command: Option<String>,
    pub exit_code: Option<i32>,
    /// The program no longer appears in the installed list.
    pub gone: bool,
}

pub trait Backend: Send + Sync + 'static {
    fn list_apps(&self) -> Result<Vec<InstalledApp>>;
    fn uninstall(&self, app: &InstalledApp, quiet: bool) -> Result<UninstallOutcome>;
    fn is_still_installed(&self, app: &InstalledApp) -> bool;
    fn scan(&self, apps: &[InstalledApp], level: ScanLevel) -> Vec<Leftover>;
    fn create_restore_point(&self, description: &str) -> Result<RestorePoint>;
    /// Wait for a click on any window; return the program file behind it.
    fn pick_window(&self) -> Result<Option<PathBuf>>;
    fn remove(&self, app_name: &str, items: &[Leftover]) -> Result<Report>;
    fn backups(&self) -> Result<Vec<Manifest>>;
    fn restore(&self, id: &str) -> Result<Vec<String>>;
    fn delete_backup(&self, id: &str) -> Result<()>;
    fn is_elevated(&self) -> bool;
    fn list_startup(&self) -> Result<Vec<startup::Entry>>;
    fn set_startup_enabled(&self, entry: &startup::Entry, enabled: bool) -> Result<()>;
    fn remove_startup(&self, entry: &startup::Entry) -> Result<Report>;
    /// The program's icon, 32 × 32, if it has one.
    fn app_icon(&self, app: &InstalledApp) -> Option<Icon>;
    /// Every tweak with its current state.
    fn tweaks(&self) -> Result<Vec<tweaks::Status>>;
    fn apply_tweak(&self, id: &str) -> Result<()>;
    fn undo_tweak(&self, id: &str) -> Result<()>;
    /// Switch off the recommended start-up entries, remembering them so
    /// they can be turned back on. Returns how many were switched off.
    fn apply_startup_recommendations(&self, entries: &[startup::Entry]) -> Result<usize>;
    /// Turn back on what applying recommendations switched off.
    fn revert_startup_recommendations(&self) -> Result<usize>;
    /// How many entries applying recommendations switched off (and can be reverted).
    fn startup_revertable(&self) -> usize;
    /// Drives (or top folders) that can be scanned.
    fn disk_roots(&self) -> Vec<PathBuf>;
    fn scan_disk(&self, root: &Path, progress: &disk::Progress) -> disk::Node;
    fn move_to_trash(&self, path: &Path) -> Result<()>;
    fn cleaner_measure(&self) -> Vec<cleaner::Found>;
    fn cleaner_clean(&self, ids: &[String]) -> cleaner::Cleaned;
    fn is_demo(&self) -> bool {
        false
    }
}

// ------------------------------------------------------------------ real

pub struct Real;

impl Backend for Real {
    fn list_apps(&self) -> Result<Vec<InstalledApp>> {
        ops::installed_apps(true)
    }

    fn uninstall(&self, app: &InstalledApp, quiet: bool) -> Result<UninstallOutcome> {
        let Some(cmd) = cmdline::uninstall_command(app, quiet) else {
            return Ok(UninstallOutcome {
                command: None,
                exit_code: None,
                gone: false,
            });
        };
        let exit_code = platform::run(&cmd)?;
        let gone = ops::wait_until_gone(app, Duration::from_secs(15));
        Ok(UninstallOutcome {
            command: Some(format!("\"{}\" {}", cmd.program, cmd.args)),
            exit_code,
            gone,
        })
    }

    fn is_still_installed(&self, app: &InstalledApp) -> bool {
        platform::is_still_installed(app)
    }

    fn scan(&self, apps: &[InstalledApp], level: ScanLevel) -> Vec<Leftover> {
        ops::find_leftovers_many(apps, level)
    }

    fn create_restore_point(&self, description: &str) -> Result<RestorePoint> {
        platform::create_restore_point(description)
    }

    fn pick_window(&self) -> Result<Option<PathBuf>> {
        platform::pick_window_program(Duration::from_secs(120))
    }

    fn remove(&self, app_name: &str, items: &[Leftover]) -> Result<Report> {
        backup::remove(app_name, items)
    }

    fn backups(&self) -> Result<Vec<Manifest>> {
        backup::list()
    }

    fn restore(&self, id: &str) -> Result<Vec<String>> {
        backup::restore(id)
    }

    fn delete_backup(&self, id: &str) -> Result<()> {
        backup::delete(id)
    }

    fn is_elevated(&self) -> bool {
        platform::is_elevated()
    }

    fn list_startup(&self) -> Result<Vec<startup::Entry>> {
        platform::list_startup()
    }

    fn set_startup_enabled(&self, entry: &startup::Entry, enabled: bool) -> Result<()> {
        platform::set_startup_enabled(entry, enabled)
    }

    fn app_icon(&self, app: &InstalledApp) -> Option<Icon> {
        platform::app_icon(app, 32)
    }

    fn tweaks(&self) -> Result<Vec<tweaks::Status>> {
        let sys =
            tweaks::system().context("tweaks change Windows settings, so they need Windows")?;
        Ok(tweaks::status(&*sys, &tweaks::default_store()))
    }

    fn apply_tweak(&self, id: &str) -> Result<()> {
        let sys = tweaks::system().context("tweaks need Windows")?;
        tweaks::apply(&*sys, &tweaks::default_store(), id)
    }

    fn undo_tweak(&self, id: &str) -> Result<()> {
        let sys = tweaks::system().context("tweaks need Windows")?;
        tweaks::undo(&*sys, &tweaks::default_store(), id)
    }

    fn apply_startup_recommendations(&self, entries: &[startup::Entry]) -> Result<usize> {
        let mut done = startup::load_applied();
        let mut count = 0;
        let mut first_error = None;
        for e in entries {
            match platform::set_startup_enabled(e, false) {
                Ok(()) => {
                    let mut off = e.clone();
                    off.enabled = false;
                    done.push(off);
                    count += 1;
                }
                Err(err) => {
                    first_error.get_or_insert(err);
                }
            }
        }
        startup::save_applied(&done)?;
        match first_error {
            Some(e) if count == 0 => Err(e),
            _ => Ok(count),
        }
    }

    fn revert_startup_recommendations(&self) -> Result<usize> {
        let mut left = Vec::new();
        let mut count = 0;
        for e in startup::load_applied() {
            match platform::set_startup_enabled(&e, true) {
                Ok(()) => count += 1,
                Err(_) => left.push(e),
            }
        }
        startup::save_applied(&left)?;
        if !left.is_empty() && count == 0 {
            anyhow::bail!("could not turn the entries back on (entries for all users need administrator rights)");
        }
        Ok(count)
    }

    fn startup_revertable(&self) -> usize {
        startup::load_applied().len()
    }

    fn disk_roots(&self) -> Vec<PathBuf> {
        if cfg!(windows) {
            // Skip A: and B:, which can be slow to probe.
            (b'C'..=b'Z')
                .map(|l| PathBuf::from(format!("{}:\\", l as char)))
                .filter(|p| p.exists())
                .collect()
        } else {
            let mut v = vec![PathBuf::from("/")];
            v.extend(std::env::var_os("HOME").map(PathBuf::from));
            v
        }
    }

    fn scan_disk(&self, root: &Path, progress: &disk::Progress) -> disk::Node {
        disk::scan(root, progress)
    }

    fn move_to_trash(&self, path: &Path) -> Result<()> {
        trash::delete(path).with_context(|| format!("moving {} to the Recycle Bin", path.display()))
    }

    fn cleaner_measure(&self) -> Vec<cleaner::Found> {
        cleaner::categories().iter().map(cleaner::measure).collect()
    }

    fn cleaner_clean(&self, ids: &[String]) -> cleaner::Cleaned {
        let mut total = cleaner::Cleaned::default();
        for c in cleaner::categories()
            .iter()
            .filter(|c| ids.iter().any(|i| i == c.id))
        {
            let done = cleaner::clean(c);
            total.bytes += done.bytes;
            total.files += done.files;
            total.skipped += done.skipped;
        }
        total
    }

    fn remove_startup(&self, entry: &startup::Entry) -> Result<Report> {
        let item = entry
            .as_leftover()
            .context("services are not removed here; uninstall their program instead")?;
        backup::remove(&format!("Start-up entry {}", entry.name), &[item])
    }
}

// ------------------------------------------------------------------ demo

pub struct Demo {
    apps: Mutex<Vec<InstalledApp>>,
    backups: Mutex<Vec<Manifest>>,
    startup: Mutex<Vec<startup::Entry>>,
    /// Cleaner categories already cleaned in this demo session.
    cleaned: Mutex<Vec<String>>,
    /// Start-up entries switched off by "Apply recommendations".
    startup_applied: Mutex<Vec<startup::Entry>>,
    /// A pretend registry and power plan, so tweaks work (and undo) for real
    /// without touching this PC.
    registry: DemoRegistry,
    tweak_store: PathBuf,
}

/// In-memory stand-in for the registry and power plans, for demo mode.
#[derive(Default)]
pub struct DemoRegistry {
    values: Mutex<std::collections::HashMap<(Hive, String, String), tweaks::RegData>>,
    power: Mutex<String>,
}

impl tweaks::System for DemoRegistry {
    fn read(&self, hive: Hive, key: &str, value: &str) -> Option<tweaks::RegData> {
        self.values
            .lock()
            .unwrap()
            .get(&(hive, key.to_lowercase(), value.to_lowercase()))
            .cloned()
    }

    fn write(&self, hive: Hive, key: &str, value: &str, data: &tweaks::RegData) -> Result<()> {
        self.values.lock().unwrap().insert(
            (hive, key.to_lowercase(), value.to_lowercase()),
            data.clone(),
        );
        Ok(())
    }

    fn delete(&self, hive: Hive, key: &str, value: &str) -> Result<()> {
        self.values
            .lock()
            .unwrap()
            .remove(&(hive, key.to_lowercase(), value.to_lowercase()));
        Ok(())
    }

    fn active_power_scheme(&self) -> Option<String> {
        Some(self.power.lock().unwrap().clone())
    }

    fn set_power_scheme(&self, guid: &str) -> Result<()> {
        *self.power.lock().unwrap() = guid.to_string();
        Ok(())
    }
}

/// A made-up 32 × 32 icon for a demo program: a rounded square in a colour
/// and with a shape picked from its name.
fn demo_icon(name: &str) -> Icon {
    let h = name.bytes().fold(2166136261u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(16777619)
    });
    let palette = [
        [0xE0, 0x6C, 0x2C],
        [0x3B, 0x7D, 0xC4],
        [0x3F, 0xA3, 0x5B],
        [0x8E, 0x5B, 0xB8],
        [0xD8, 0xA2, 0x2A],
        [0x2F, 0x9C, 0xA8],
        [0xC0, 0x4F, 0x45],
        [0x5B, 0x6E, 0x8C],
    ];
    let bg = palette[(h % palette.len() as u32) as usize];
    let shape = (h / 8) % 4;
    let size = 32u32;
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 - 15.5, y as f32 - 15.5);
            // Rounded square with a 6 px corner radius.
            let (qx, qy) = ((fx.abs() - 9.5).max(0.0), (fy.abs() - 9.5).max(0.0));
            let inside = (qx * qx + qy * qy).sqrt() <= 6.0;
            let mark = match shape {
                0 => (fx * fx + fy * fy).sqrt() < 7.0,
                1 => fx.abs() + fy.abs() < 8.5,
                2 => {
                    let r = (fx * fx + fy * fy).sqrt();
                    (4.5..8.0).contains(&r)
                }
                _ => fx.abs() < 7.5 && fy.abs() < 2.5 || fy.abs() < 7.5 && fx.abs() < 2.5,
            };
            let c = if mark { [0xFF, 0xFF, 0xFF] } else { bg };
            rgba.extend_from_slice(&c);
            rgba.push(if inside { 0xFF } else { 0 });
        }
    }
    Icon {
        width: size,
        height: size,
        rgba,
    }
}

/// A made-up drive for the demo: folders and files with plausible sizes.
fn demo_tree(root: &str) -> disk::Node {
    use disk::{Kind, Node};
    const GB: u64 = 1 << 30;
    const MB: u64 = 1 << 20;
    fn file(name: &str, size: u64) -> Node {
        Node {
            name: name.into(),
            kind: Kind::File,
            size,
            files: 1,
            children: Vec::new(),
        }
    }
    fn group(n: u64, size: u64) -> Node {
        Node {
            name: format!("{n} smaller files"),
            kind: Kind::Grouped,
            size,
            files: n,
            children: Vec::new(),
        }
    }
    fn folder(name: &str, mut children: Vec<Node>) -> Node {
        children.sort_by_key(|c| std::cmp::Reverse(c.size));
        Node {
            name: name.into(),
            kind: Kind::Folder,
            size: children.iter().map(|c| c.size).sum(),
            files: children.iter().map(|c| c.files).sum(),
            children,
        }
    }
    let videos = folder(
        "Videos",
        vec![
            file("holiday-2025.mp4", 7 * GB),
            file("drone-footage.mkv", 4 * GB),
            file("talk-recording.mov", 2 * GB + 300 * MB),
            file("birthday.mp4", GB + 600 * MB),
            group(214, 900 * MB),
        ],
    );
    let pictures = folder(
        "Pictures",
        vec![
            folder(
                "Camera Roll",
                vec![
                    file("IMG_2041.raw", 48 * MB),
                    file("IMG_2042.raw", 47 * MB),
                    group(3120, 9 * GB),
                ],
            ),
            folder("Screenshots", vec![group(820, GB + 200 * MB)]),
            file("panorama.tif", 610 * MB),
        ],
    );
    let downloads = folder(
        "Downloads",
        vec![
            file("os-image.iso", 5 * GB + 400 * MB),
            file("game-installer.exe", 3 * GB),
            file("dataset.zip", 2 * GB + 100 * MB),
            file("driver-pack.7z", 900 * MB),
            file("manual.pdf", 40 * MB),
            group(560, GB + 700 * MB),
        ],
    );
    let appdata = folder(
        "AppData",
        vec![
            folder(
                "Local",
                vec![
                    folder("Temp", vec![group(4210, GB + 800 * MB)]),
                    folder("Packages", vec![group(18_400, 6 * GB)]),
                    folder(
                        "Nimbus",
                        vec![
                            file("sync-cache.db", 2 * GB + 200 * MB),
                            group(90, 300 * MB),
                        ],
                    ),
                    folder("D3DSCache", vec![group(1034, 500 * MB)]),
                ],
            ),
            folder(
                "Roaming",
                vec![
                    folder("Code Loom", vec![group(6200, GB + 900 * MB)]),
                    group(2400, 800 * MB),
                ],
            ),
        ],
    );
    let user = folder(
        "you",
        vec![
            videos,
            pictures,
            downloads,
            appdata,
            folder("Documents", vec![group(5300, 6 * GB)]),
        ],
    );
    let games = folder(
        "Games",
        vec![
            folder(
                "Driftwood Saga",
                vec![
                    file("data0.pak", 18 * GB),
                    file("data1.pak", 14 * GB),
                    file("movies.pak", 6 * GB),
                    group(4100, 3 * GB),
                ],
            ),
            folder(
                "Harbor Racing",
                vec![file("tracks.pak", 11 * GB), group(2200, 4 * GB)],
            ),
        ],
    );
    let windows = folder(
        "Windows",
        vec![
            folder("System32", vec![group(16_800, 6 * GB)]),
            folder("WinSxS", vec![group(74_000, 9 * GB)]),
            folder("SoftwareDistribution", vec![group(96, 2 * GB + 700 * MB)]),
            folder("Installer", vec![group(410, 4 * GB)]),
            group(9_200, 2 * GB),
        ],
    );
    let program_files = folder(
        "Program Files",
        vec![
            folder("CodeLoom IDE", vec![group(9_800, 2 * GB + 200 * MB)]),
            folder("PixelForge Studio", vec![group(3_100, GB + 300 * MB)]),
            folder("Fernway Browser", vec![group(420, 420 * MB)]),
            group(21_000, 7 * GB),
        ],
    );
    folder(
        root,
        vec![
            folder("Users", vec![user]),
            games,
            windows,
            program_files,
            folder("ProgramData", vec![group(12_000, 3 * GB)]),
            file("pagefile.sys", 12 * GB),
            file("hiberfil.sys", 6 * GB + 400 * MB),
        ],
    )
}

fn demo_startup() -> Vec<startup::Entry> {
    let run = |hive, name: &str, cmd: &str, enabled, missing| startup::Entry {
        name: name.into(),
        command: cmd.into(),
        source: startup::Source::Registry {
            key: RegPath::new(hive, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run"),
            value: name.into(),
            once: false,
        },
        enabled,
        file: Some(
            cmd.trim_matches('"')
                .split("\" ")
                .next()
                .unwrap_or(cmd)
                .into(),
        ),
        missing,
    };
    vec![
        run(Hive::CurrentUser, "NimbusSync", r#""C:\Users\you\AppData\Local\Nimbus\nimbus.exe" --background"#, true, false),
        run(Hive::CurrentUser, "KestrelMailNotifier", r#""C:\Users\you\AppData\Local\Kestrel\notify.exe""#, false, false),
        run(Hive::LocalMachine, "HarborVPN", r#""C:\Program Files\Harbor VPN\harbor-tray.exe""#, true, false),
        run(Hive::LocalMachine, "OldWidgetronTray", r#""C:\Program Files\Widgetron\tray.exe""#, true, true),
        startup::Entry {
            name: "Orbit Screenshot Tool".into(),
            command: r"C:\Users\you\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup\Orbit Screenshot Tool.lnk".into(),
            source: startup::Source::Folder {
                path: PathBuf::from(r"C:\Users\you\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup\Orbit Screenshot Tool.lnk"),
                all_users: false,
            },
            enabled: true,
            file: None,
            missing: false,
        },
        startup::Entry {
            name: "Driftwood Updater".into(),
            command: r#""C:\Program Files\Driftwood\updater.exe" --logon"#.into(),
            source: startup::Source::Task { path: r"\Driftwood\Driftwood Updater".into() },
            enabled: true,
            file: Some(r"C:\Program Files\Driftwood\updater.exe".into()),
            missing: false,
        },
        startup::Entry {
            name: "CodeLoom Licensing Service".into(),
            command: r#""C:\Program Files\CodeLoom IDE\licensing.exe""#.into(),
            source: startup::Source::Service { name: "CodeLoomLicensing".into() },
            enabled: true,
            file: Some(r"C:\Program Files\CodeLoom IDE\licensing.exe".into()),
            missing: false,
        },
    ]
}

fn sample(
    name: &str,
    version: &str,
    publisher: &str,
    size_mb: u64,
    date: &str,
    machine: bool,
) -> InstalledApp {
    let folder = name.split(" (").next().unwrap_or(name);
    let (hive, base) = if machine {
        (
            Hive::LocalMachine,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        )
    } else {
        (
            Hive::CurrentUser,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        )
    };
    let id = format!("{}_is1", folder.replace(' ', ""));
    let install = if machine {
        format!(r"C:\Program Files\{folder}")
    } else {
        format!(r"C:\Users\you\AppData\Local\Programs\{folder}")
    };
    InstalledApp {
        registry_key: Some(RegPath::new(hive, format!(r"{base}\{id}"))),
        id,
        name: name.into(),
        version: Some(version.into()),
        publisher: Some(publisher.into()),
        uninstall_string: Some(format!(r#""{install}\unins000.exe""#)),
        install_location: Some(PathBuf::from(install)),
        quiet_uninstall_string: None,
        install_date: Some(date.into()),
        estimated_size_kb: Some(size_mb * 1024),
        display_icon: None,
        is_msi: false,
        is_system: false,
        store: None,
    }
}

impl Demo {
    pub fn new() -> Self {
        let mut apps = vec![
            sample(
                "Widgetron 2.1 (x64)",
                "2.1.0",
                "Acme Inc.",
                84,
                "20250312",
                true,
            ),
            sample(
                "PixelForge Studio",
                "5.4.2",
                "Lumen Labs",
                1210,
                "20251102",
                true,
            ),
            sample(
                "Quillpad Notes",
                "3.0.1",
                "Quill Software",
                46,
                "20240520",
                false,
            ),
            sample(
                "Harbor VPN Client",
                "1.9.7",
                "Harbor Networks",
                132,
                "20250827",
                true,
            ),
            sample(
                "TinyZip Archiver",
                "24.05",
                "Ostrava Tools",
                6,
                "20240911",
                true,
            ),
            sample(
                "Nimbus Sync",
                "12.3.0",
                "Nimbus Cloud Ltd",
                310,
                "20251201",
                false,
            ),
            sample(
                "Spectra Media Player",
                "4.2.0",
                "Spectra Project",
                98,
                "20230714",
                true,
            ),
            sample(
                "CodeLoom IDE",
                "2026.1",
                "Loomworks",
                2240,
                "20260105",
                true,
            ),
            sample(
                "Fernway Browser",
                "131.0.2",
                "Fernway Foundation",
                420,
                "20251119",
                true,
            ),
            sample(
                "Driftwood Game Launcher",
                "8.0.3",
                "Driftwood Entertainment",
                760,
                "20250630",
                true,
            ),
            sample(
                "Kestrel Mail",
                "6.1",
                "Kestrel Mail Team",
                188,
                "20240302",
                false,
            ),
            sample(
                "Orbit Screenshot Tool",
                "1.2.0",
                "Orbit Apps",
                12,
                "20251010",
                false,
            ),
        ];
        let mut rt = sample(
            "Microsoft Visual C++ 2022 Redistributable (x64)",
            "14.40",
            "Microsoft Corporation",
            25,
            "20240101",
            true,
        );
        rt.is_system = true;
        apps.push(rt);
        apps.extend(
            [
                (
                    "Lumen Photos",
                    "Lumen Labs",
                    "2026.11.0.0",
                    "LumenLabs.Photos",
                    "20261120",
                ),
                (
                    "Skyline Weather",
                    "Skyline Apps",
                    "4.12.3.0",
                    "SkylineApps.Weather",
                    "20250402",
                ),
            ]
            .map(|(name, publisher, version, pkg, date)| {
                let full = format!("{pkg}_{version}_x64__demo8wekyb3d");
                let mut a = InstalledApp::manual(name, Some(publisher), None);
                a.id = full.clone();
                a.version = Some(version.into());
                a.install_date = Some(date.into());
                a.store = Some(StorePackage {
                    install_dir: Some(PathBuf::from(format!(
                        r"C:\Program Files\WindowsApps\{full}"
                    ))),
                    full_name: full,
                    family_name: format!("{pkg}_demo8wekyb3d"),
                    logo: None,
                });
                a
            }),
        );
        Self {
            apps: Mutex::new(apps),
            backups: Mutex::new(Vec::new()),
            startup: Mutex::new(demo_startup()),
            cleaned: Mutex::new(Vec::new()),
            startup_applied: Mutex::new(Vec::new()),
            registry: {
                let r = DemoRegistry::default();
                // Balanced, as on most PCs.
                *r.power.lock().unwrap() = "381b4222-f694-41f0-9685-ff5bb260df2e".into();
                r
            },
            // A throwaway file, so demo tweaks never mix with real ones.
            tweak_store: std::env::temp_dir().join(format!(
                "ferrosweep-demo-tweaks-{}.json",
                std::process::id()
            )),
        }
    }
}

fn leftover(target: Target, confidence: Confidence, reason: &str, size: Option<u64>) -> Leftover {
    Leftover {
        target,
        confidence,
        reason: reason.into(),
        size,
        owner: None,
    }
}

impl Backend for Demo {
    fn list_apps(&self) -> Result<Vec<InstalledApp>> {
        std::thread::sleep(Duration::from_millis(300));
        Ok(self.apps.lock().unwrap().clone())
    }

    fn uninstall(&self, app: &InstalledApp, _quiet: bool) -> Result<UninstallOutcome> {
        std::thread::sleep(Duration::from_millis(1500));
        self.apps.lock().unwrap().retain(|a| a.id != app.id);
        Ok(UninstallOutcome {
            command: app.uninstall_string.clone(),
            exit_code: Some(0),
            gone: true,
        })
    }

    fn is_still_installed(&self, app: &InstalledApp) -> bool {
        self.apps.lock().unwrap().iter().any(|a| a.id == app.id)
    }

    fn scan(&self, apps: &[InstalledApp], level: ScanLevel) -> Vec<Leftover> {
        std::thread::sleep(Duration::from_millis(900));
        let mut all = Vec::new();
        for app in apps {
            let mut items = demo_leftovers(app, level);
            if apps.len() > 1 {
                items
                    .iter_mut()
                    .for_each(|l| l.owner = Some(app.name.clone()));
            }
            all.extend(items);
        }
        all
    }

    fn create_restore_point(&self, _description: &str) -> Result<RestorePoint> {
        std::thread::sleep(Duration::from_millis(1200));
        Ok(RestorePoint::Created)
    }

    fn pick_window(&self) -> Result<Option<PathBuf>> {
        std::thread::sleep(Duration::from_millis(1500));
        Ok(Some(PathBuf::from(
            r"C:\Program Files\CodeLoom IDE\bin\codeloom.exe",
        )))
    }

    fn remove(&self, app_name: &str, items: &[Leftover]) -> Result<Report> {
        std::thread::sleep(Duration::from_millis(800));
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let id = format!("{now}-demo");
        self.backups.lock().unwrap().insert(
            0,
            Manifest {
                id: id.clone(),
                created_unix: now,
                app_name: app_name.into(),
                entries: items
                    .iter()
                    .map(|l| Entry::Path {
                        original: PathBuf::from(l.target.to_string()),
                        stored: PathBuf::new(),
                    })
                    .collect(),
                restored: false,
            },
        );
        Ok(Report {
            backup_id: Some(id),
            removed: items.len(),
            failed: Vec::new(),
        })
    }

    fn backups(&self) -> Result<Vec<Manifest>> {
        Ok(self.backups.lock().unwrap().clone())
    }

    fn restore(&self, id: &str) -> Result<Vec<String>> {
        let mut b = self.backups.lock().unwrap();
        match b.iter_mut().find(|m| m.id == id) {
            Some(m) => {
                m.restored = true;
                Ok(Vec::new())
            }
            None => bail!("no backup named {id:?}"),
        }
    }

    fn delete_backup(&self, id: &str) -> Result<()> {
        self.backups.lock().unwrap().retain(|m| m.id != id);
        Ok(())
    }

    fn disk_roots(&self) -> Vec<PathBuf> {
        vec![PathBuf::from(r"C:\"), PathBuf::from(r"D:\")]
    }

    fn scan_disk(&self, root: &Path, progress: &disk::Progress) -> disk::Node {
        use std::sync::atomic::Ordering;
        let tree = demo_tree(&root.display().to_string());
        // Pretend to work through it, so the progress display shows.
        let steps = 20u64;
        for i in 1..=steps {
            if progress.cancel.load(Ordering::Relaxed) {
                break;
            }
            progress
                .files
                .store(tree.files * i / steps, Ordering::Relaxed);
            progress
                .bytes
                .store(tree.size * i / steps, Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(60));
        }
        tree
    }

    fn app_icon(&self, app: &InstalledApp) -> Option<Icon> {
        // A couple of programs have none, to show the letter badge.
        if app.name.starts_with('Q') || app.name.starts_with("Microsoft") {
            return None;
        }
        Some(demo_icon(&app.name))
    }

    fn tweaks(&self) -> Result<Vec<tweaks::Status>> {
        Ok(tweaks::status(&self.registry, &self.tweak_store))
    }

    fn apply_tweak(&self, id: &str) -> Result<()> {
        std::thread::sleep(Duration::from_millis(300));
        tweaks::apply(&self.registry, &self.tweak_store, id)
    }

    fn undo_tweak(&self, id: &str) -> Result<()> {
        std::thread::sleep(Duration::from_millis(300));
        tweaks::undo(&self.registry, &self.tweak_store, id)
    }

    fn apply_startup_recommendations(&self, entries: &[startup::Entry]) -> Result<usize> {
        let mut list = self.startup.lock().unwrap();
        let mut applied = self.startup_applied.lock().unwrap();
        for e in entries {
            for item in list.iter_mut().filter(|x| x.source == e.source) {
                item.enabled = false;
                applied.push(item.clone());
            }
        }
        Ok(entries.len())
    }

    fn revert_startup_recommendations(&self) -> Result<usize> {
        let mut list = self.startup.lock().unwrap();
        let applied = std::mem::take(&mut *self.startup_applied.lock().unwrap());
        for e in &applied {
            for item in list.iter_mut().filter(|x| x.source == e.source) {
                item.enabled = true;
            }
        }
        Ok(applied.len())
    }

    fn startup_revertable(&self) -> usize {
        self.startup_applied.lock().unwrap().len()
    }

    fn move_to_trash(&self, _path: &Path) -> Result<()> {
        std::thread::sleep(Duration::from_millis(300));
        Ok(())
    }

    fn cleaner_measure(&self) -> Vec<cleaner::Found> {
        std::thread::sleep(Duration::from_millis(700));
        let sizes: &[(&str, u64, u64)] = &[
            ("user-temp", 1_840_000_000, 4_210),
            ("windows-temp", 312_000_000, 380),
            ("crash", 960_000_000, 7),
            ("thumbnails", 148_000_000, 12),
            ("shaders", 523_000_000, 1_034),
            ("windows-update", 2_710_000_000, 96),
            ("delivery-optimization", 1_120_000_000, 41),
            ("browsers", 1_395_000_000, 22_870),
            ("recycle-bin", 4_480_000_000, 318),
        ];
        let done = self.cleaned.lock().unwrap();
        cleaner::categories()
            .iter()
            .map(|c| {
                let (bytes, files) = sizes
                    .iter()
                    .find(|(id, _, _)| *id == c.id && !done.iter().any(|d| d == c.id))
                    .map_or((0, 0), |&(_, b, f)| (b, f));
                cleaner::Found {
                    id: c.id.into(),
                    name: c.name.into(),
                    description: c.description.into(),
                    default_on: c.default_on,
                    needs_admin: c.needs_admin,
                    bytes,
                    files,
                }
            })
            .collect()
    }

    fn cleaner_clean(&self, ids: &[String]) -> cleaner::Cleaned {
        let before = self.cleaner_measure();
        std::thread::sleep(Duration::from_millis(900));
        self.cleaned.lock().unwrap().extend(ids.iter().cloned());
        let mut c = cleaner::Cleaned::default();
        for f in before.iter().filter(|f| ids.contains(&f.id)) {
            c.bytes += f.bytes;
            c.files += f.files.saturating_sub(3);
            c.skipped += f.files.min(3);
        }
        c
    }

    fn is_elevated(&self) -> bool {
        true
    }

    fn list_startup(&self) -> Result<Vec<startup::Entry>> {
        std::thread::sleep(Duration::from_millis(400));
        Ok(self.startup.lock().unwrap().clone())
    }

    fn set_startup_enabled(&self, entry: &startup::Entry, enabled: bool) -> Result<()> {
        for e in self
            .startup
            .lock()
            .unwrap()
            .iter_mut()
            .filter(|e| e.source == entry.source)
        {
            e.enabled = enabled;
        }
        Ok(())
    }

    fn remove_startup(&self, entry: &startup::Entry) -> Result<Report> {
        self.startup
            .lock()
            .unwrap()
            .retain(|e| e.source != entry.source);
        let items: Vec<Leftover> = entry.as_leftover().into_iter().collect();
        self.remove(&format!("Start-up entry {}", entry.name), &items)
    }

    fn is_demo(&self) -> bool {
        true
    }
}

fn demo_leftovers(app: &InstalledApp, level: ScanLevel) -> Vec<Leftover> {
    let folder = app.name.split(" (").next().unwrap_or(&app.name).to_string();
    let publisher = app.publisher.clone().unwrap_or_default();
    let first = folder.split(' ').next().unwrap_or(&folder).to_string();
    let mut items = vec![
        match &app.store {
            Some(pkg) => leftover(
                Target::Path {
                    path: PathBuf::from(format!(
                        r"C:\Users\you\AppData\Local\Packages\{}",
                        pkg.family_name
                    )),
                    is_dir: true,
                },
                Confidence::High,
                "the Store app's data folder",
                Some(41_943_040),
            ),
            None => leftover(
                Target::Path {
                    path: app.install_location.clone().unwrap_or_default(),
                    is_dir: true,
                },
                Confidence::High,
                "install location",
                Some(3_481_600),
            ),
        },
        leftover(
            Target::Path {
                path: PathBuf::from(format!(r"C:\Users\you\AppData\Roaming\{folder}")),
                is_dir: true,
            },
            Confidence::High,
            "name matches the app (exact)",
            Some(18_874_368),
        ),
        leftover(
            Target::Path {
                path: PathBuf::from(format!(r"C:\ProgramData\{publisher}")),
                is_dir: true,
            },
            Confidence::Medium,
            "publisher folder that only holds this app's data",
            Some(524_288),
        ),
        leftover(
            Target::Path {
                path: PathBuf::from(format!(r"C:\Users\you\Desktop\{folder}.lnk")),
                is_dir: false,
            },
            Confidence::High,
            "name matches the app (exact)",
            Some(1_412),
        ),
        leftover(
            Target::RegKey(RegPath::new(
                Hive::CurrentUser,
                format!(r"SOFTWARE\{publisher}\{folder}"),
            )),
            Confidence::High,
            "app key inside the publisher's key",
            None,
        ),
        leftover(
            Target::RegValue {
                key: RegPath::new(
                    Hive::CurrentUser,
                    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run",
                ),
                value: format!("{first}Tray"),
            },
            Confidence::High,
            "starts the app when Windows starts",
            None,
        ),
        leftover(
            Target::Path {
                path: PathBuf::from(format!(r"C:\Users\you\AppData\Local\Temp\{first}")),
                is_dir: true,
            },
            Confidence::Medium,
            "name matches the app (strong)",
            Some(73_400_320),
        ),
        leftover(
            Target::Path {
                path: PathBuf::from(format!(r"C:\Users\you\Documents\{first} Projects")),
                is_dir: true,
            },
            Confidence::Low,
            "key shares a word with the app name",
            Some(5_242_880),
        ),
        leftover(
            Target::RegKey(RegPath::new(
                Hive::CurrentUser,
                format!(r"SOFTWARE\Classes\{first}.Document"),
            )),
            Confidence::High,
            "file type that opens with the app",
            None,
        ),
        leftover(
            Target::Service {
                name: format!("{first}Update"),
                key: RegPath::new(
                    Hive::LocalMachine,
                    format!(r"SYSTEM\CurrentControlSet\Services\{first}Update"),
                ),
            },
            Confidence::High,
            "Windows service that runs the app's code",
            None,
        ),
    ];
    let min = level.min_confidence();
    items.retain(|l| l.confidence >= min);
    items
}
