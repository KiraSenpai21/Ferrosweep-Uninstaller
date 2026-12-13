//! What the GUI talks to: the real system, or a demo with sample data
//! (`ferrosweep-gui --demo`) for trying the interface anywhere.

use anyhow::{bail, Context, Result};
use ferrosweep::backup::{self, Entry, Manifest, Report};
use ferrosweep::model::{
    Confidence, Hive, InstalledApp, Leftover, RegPath, RestorePoint, ScanLevel, Target,
};
use ferrosweep::{cmdline, ops, platform, startup};
use std::path::PathBuf;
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
        Self {
            apps: Mutex::new(apps),
            backups: Mutex::new(Vec::new()),
            startup: Mutex::new(demo_startup()),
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
        leftover(
            Target::Path {
                path: app.install_location.clone().unwrap_or_default(),
                is_dir: true,
            },
            Confidence::High,
            "install location",
            Some(3_481_600),
        ),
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
