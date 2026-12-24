//! Windows: registry access, uninstaller launching and scan locations.

use crate::cmdline::{self, Command};
use crate::leftovers::{self, path_within, ScanRoot};
use crate::matcher::{AppMatcher, MatchStrength};
use crate::model::{Confidence, Hive, InstalledApp, Leftover, RegPath, RestorePoint, Target};
use crate::{startup, winfmt};
use anyhow::{bail, Context, Result};
use std::collections::HashSet;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use winreg::enums::*;
use winreg::RegKey;

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
const UNINSTALL_WOW: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";

/// Keys directly under `SOFTWARE` that are never flagged as a whole.
const PROTECTED_SOFTWARE_KEYS: &[&str] = &[
    "classes",
    "clients",
    "microsoft",
    "policies",
    "registeredapplications",
    "wow6432node",
    "odbc",
    "partner",
    "defaults",
    "description",
    "hardware",
    "system",
    "setup",
    "intel",
    "nvidia corporation",
    "amd",
    "realtek",
    "google",
    "apple inc.",
    "mozilla",
];

fn root(h: Hive) -> RegKey {
    RegKey::predef(match h {
        Hive::LocalMachine => HKEY_LOCAL_MACHINE,
        Hive::CurrentUser => HKEY_CURRENT_USER,
    })
}

fn open(p: &RegPath) -> std::io::Result<RegKey> {
    root(p.hive).open_subkey_with_flags(&p.path, KEY_READ | KEY_WOW64_64KEY)
}

fn get_str(k: &RegKey, name: &str) -> Option<String> {
    k.get_value::<String, _>(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn get_u32(k: &RegKey, name: &str) -> Option<u32> {
    k.get_value::<u32, _>(name).ok()
}

pub fn list_apps() -> Result<Vec<InstalledApp>> {
    let mut apps = Vec::new();
    let sources = [
        (Hive::LocalMachine, UNINSTALL),
        (Hive::LocalMachine, UNINSTALL_WOW),
        (Hive::CurrentUser, UNINSTALL),
        (Hive::CurrentUser, UNINSTALL_WOW),
    ];
    for (hive, base) in sources {
        let parent = RegPath::new(hive, base);
        let Ok(list) = open(&parent) else { continue };
        for id in list.enum_keys().flatten() {
            let Ok(k) = list.open_subkey_with_flags(&id, KEY_READ | KEY_WOW64_64KEY) else {
                continue;
            };
            let Some(name) = get_str(&k, "DisplayName") else {
                continue;
            };
            let uninstall_string = get_str(&k, "UninstallString");
            let is_msi = get_u32(&k, "WindowsInstaller") == Some(1);
            let release_type = get_str(&k, "ReleaseType")
                .unwrap_or_default()
                .to_ascii_lowercase();
            let is_system = get_u32(&k, "SystemComponent") == Some(1)
                || get_str(&k, "ParentKeyName").is_some()
                || release_type.contains("update")
                || release_type.contains("hotfix")
                || (uninstall_string.is_none() && !is_msi);
            apps.push(InstalledApp {
                registry_key: Some(parent.join(&id)),
                id,
                name,
                version: get_str(&k, "DisplayVersion"),
                publisher: get_str(&k, "Publisher"),
                install_location: get_str(&k, "InstallLocation")
                    .map(|p| PathBuf::from(cmdline::expand_env(p.trim_matches('"')))),
                uninstall_string,
                quiet_uninstall_string: get_str(&k, "QuietUninstallString"),
                install_date: get_str(&k, "InstallDate"),
                estimated_size_kb: get_u32(&k, "EstimatedSize").map(u64::from),
                display_icon: get_str(&k, "DisplayIcon"),
                is_msi,
                is_system,
                store: None,
            });
        }
    }
    apps.extend(list_store_apps());
    Ok(apps)
}

pub fn is_still_installed(app: &InstalledApp) -> bool {
    if let Some(pkg) = &app.store {
        // Windows keeps a key per package the user has; it goes on removal.
        return open(&RegPath::new(
            Hive::CurrentUser,
            crate::store::repository_key(pkg),
        ))
        .is_ok();
    }
    app.registry_key.as_ref().is_some_and(|k| open(k).is_ok())
}

/// Folders Windows manages itself; nothing in them is ever removed.
pub fn untouchable_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    for var in ["ProgramW6432", "ProgramFiles"] {
        if let Some(pf) = env_path(var) {
            v.push(pf.join("WindowsApps"));
        }
    }
    if let Some(root) = env_path("SystemRoot") {
        v.push(root.join("WinSxS"));
        v.push(root.join("SystemApps"));
    }
    v
}

/// The current user's Microsoft Store apps, through Windows' package
/// manager. An empty list if that fails (for example on Windows Server
/// without the Store).
fn list_store_apps() -> Vec<InstalledApp> {
    let out = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            crate::store::LIST_SCRIPT,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    match out {
        Ok(o) if o.status.success() => {
            crate::store::parse_list(&String::from_utf8_lossy(&o.stdout)).unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

/// Administrator rights are needed to change machine-wide programs.
pub fn is_elevated() -> bool {
    root(Hive::LocalMachine)
        .open_subkey_with_flags("SOFTWARE", KEY_WRITE | KEY_WOW64_64KEY)
        .is_ok()
}

/// Run a command and wait for it. Arguments are passed through verbatim,
/// exactly as the installer registered them.
pub fn run(cmd: &Command) -> Result<Option<i32>> {
    let status = std::process::Command::new(&cmd.program)
        .raw_arg(&cmd.args)
        .status()
        .with_context(|| format!("starting {}", cmd.program))?;
    Ok(status.code())
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

pub fn file_scan_roots() -> Vec<ScanRoot> {
    let mut roots: Vec<ScanRoot> = Vec::new();
    let mut add = |p: Option<PathBuf>, cap: Confidence| {
        if let Some(p) = p {
            if !roots
                .iter()
                .any(|r| path_within(&r.path, &p) && path_within(&p, &r.path))
            {
                roots.push(ScanRoot::capped(p, cap));
            }
        }
    };
    let pf = env_path("ProgramW6432").or_else(|| env_path("ProgramFiles"));
    let pf86 = env_path("ProgramFiles(x86)");
    let program_data = env_path("ProgramData");
    let appdata = env_path("APPDATA");
    let local = env_path("LOCALAPPDATA");
    let profile = env_path("USERPROFILE");
    let public = env_path("PUBLIC");
    let start_menu = r"Microsoft\Windows\Start Menu\Programs";

    add(pf.clone(), Confidence::High);
    add(pf86.clone(), Confidence::High);
    add(pf.map(|p| p.join("Common Files")), Confidence::High);
    add(pf86.map(|p| p.join("Common Files")), Confidence::High);
    add(program_data.clone(), Confidence::High);
    add(appdata.clone(), Confidence::High);
    add(local.clone(), Confidence::High);
    add(local.as_ref().map(|p| p.join("Programs")), Confidence::High);
    add(
        profile.as_ref().map(|p| p.join(r"AppData\LocalLow")),
        Confidence::High,
    );
    add(appdata.map(|p| p.join(start_menu)), Confidence::High);
    add(program_data.map(|p| p.join(start_menu)), Confidence::High);
    add(
        profile.as_ref().map(|p| p.join("Desktop")),
        Confidence::High,
    );
    add(public.map(|p| p.join("Desktop")), Confidence::High);
    // Temp folders are shared scratch space; documents are user data.
    add(local.map(|p| p.join("Temp")), Confidence::Medium);
    add(profile.map(|p| p.join("Documents")), Confidence::Low);
    roots
}

pub fn protected_paths() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = [
        "SystemRoot",
        "windir",
        "USERPROFILE",
        "PUBLIC",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
    ]
    .into_iter()
    .filter_map(env_path)
    .collect();
    if let Some(drive) = std::env::var_os("SystemDrive") {
        v.push(PathBuf::from(format!("{}\\Users", drive.to_string_lossy())));
    }
    v
}

fn key_leftover(key: RegPath, confidence: Confidence, reason: &str) -> Leftover {
    Leftover {
        target: Target::RegKey(key),
        confidence,
        reason: reason.into(),
        size: None,
        owner: None,
    }
}

/// Look for the app's keys under `SOFTWARE` (and `SOFTWARE\WOW6432Node`).
fn scan_software(m: &AppMatcher, out: &mut Vec<Leftover>) {
    for hive in [Hive::CurrentUser, Hive::LocalMachine] {
        for base in ["SOFTWARE", r"SOFTWARE\WOW6432Node"] {
            let parent = RegPath::new(hive, base);
            let Ok(k) = open(&parent) else { continue };
            for name in k.enum_keys().flatten() {
                let protected =
                    PROTECTED_SOFTWARE_KEYS.contains(&name.to_ascii_lowercase().as_str());
                let Some(strength) = m.classify(&name) else {
                    continue;
                };
                let key = parent.join(&name);
                match strength {
                    MatchStrength::Exact | MatchStrength::Strong if !protected => out.push(
                        key_leftover(key, Confidence::High, "settings key named after the app"),
                    ),
                    MatchStrength::Token if !protected => out.push(key_leftover(
                        key,
                        Confidence::Low,
                        "key shares a word with the app name",
                    )),
                    MatchStrength::Publisher => {
                        scan_publisher_key(m, &k, &key, &name, protected, out)
                    }
                    _ => {}
                }
            }
        }
    }
}

fn scan_publisher_key(
    m: &AppMatcher,
    parent: &RegKey,
    key: &RegPath,
    name: &str,
    protected: bool,
    out: &mut Vec<Leftover>,
) {
    let Ok(pk) = parent.open_subkey_with_flags(name, KEY_READ | KEY_WOW64_64KEY) else {
        return;
    };
    let children: Vec<String> = pk.enum_keys().flatten().collect();
    let has_values = pk.enum_values().next().is_some();
    let matched: Vec<&String> = children.iter().filter(|c| m.is_app_name(c)).collect();
    if !protected && !has_values && matched.len() == children.len() {
        out.push(key_leftover(
            key.clone(),
            Confidence::Medium,
            "publisher key that only holds this app's settings",
        ));
        return;
    }
    let cap = if protected {
        Confidence::Medium
    } else {
        Confidence::High
    };
    for c in matched {
        out.push(key_leftover(
            key.join(c),
            cap,
            "app key inside the publisher's key",
        ));
    }
}

fn points_into(data: &str, dir: Option<&Path>) -> bool {
    dir.is_some_and(|d| leftovers::refers_to(data, d))
}

/// `App Paths` registrations and `Applications\<exe>` entries.
fn scan_exe_registrations(m: &AppMatcher, install_dir: Option<&Path>, out: &mut Vec<Leftover>) {
    let bases = [
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths",
        r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\App Paths",
        r"SOFTWARE\Classes\Applications",
    ];
    for hive in [Hive::CurrentUser, Hive::LocalMachine] {
        for base in bases {
            let parent = RegPath::new(hive, base);
            let Ok(k) = open(&parent) else { continue };
            for exe in k.enum_keys().flatten() {
                let Ok(sub) = k.open_subkey_with_flags(&exe, KEY_READ | KEY_WOW64_64KEY) else {
                    continue;
                };
                let target = get_str(&sub, "")
                    .or_else(|| get_str(&sub, "Path"))
                    .unwrap_or_default();
                let stem = exe.rsplit_once('.').map_or(exe.as_str(), |(s, _)| s);
                if points_into(&target, install_dir) {
                    out.push(key_leftover(
                        parent.join(&exe),
                        Confidence::High,
                        "registers a program from the install folder",
                    ));
                } else if m.is_app_name(stem) {
                    out.push(key_leftover(
                        parent.join(&exe),
                        Confidence::Medium,
                        "registers an executable named after the app",
                    ));
                }
            }
        }
    }
}

/// Start-up entries that launch something from the app.
fn scan_autostart(m: &AppMatcher, install_dir: Option<&Path>, out: &mut Vec<Leftover>) {
    let bases = [
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run",
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\RunOnce",
        r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run",
        r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\RunOnce",
    ];
    for hive in [Hive::CurrentUser, Hive::LocalMachine] {
        for base in bases {
            let key = RegPath::new(hive, base);
            let Ok(k) = open(&key) else { continue };
            for (value, _) in k.enum_values().flatten() {
                let data = get_str(&k, &value).unwrap_or_default();
                let confidence = if points_into(&data, install_dir) {
                    Confidence::High
                } else if m.is_app_name(&value) {
                    Confidence::Medium
                } else {
                    continue;
                };
                out.push(Leftover {
                    target: Target::RegValue {
                        key: key.clone(),
                        value,
                    },
                    confidence,
                    reason: "starts the app when Windows starts".into(),
                    size: None,
                    owner: None,
                });
            }
        }
    }
}

pub fn scan_registry(
    app: &InstalledApp,
    m: &AppMatcher,
    install_dir: Option<&Path>,
) -> Vec<Leftover> {
    let mut out = Vec::new();
    if let Some(key) = &app.registry_key {
        if open(key).is_ok() {
            out.push(key_leftover(
                key.clone(),
                Confidence::High,
                "the app's entry in the installed-programs list",
            ));
        }
    }
    scan_software(m, &mut out);
    scan_exe_registrations(m, install_dir, &mut out);
    scan_autostart(m, install_dir, &mut out);
    // These three each walk thousands of keys, so they run side by side.
    std::thread::scope(|s| {
        let types = s.spawn(|| scan_file_types(m, install_dir));
        let com = s.spawn(|| scan_com_and_shell(m, install_dir));
        let services = s.spawn(|| scan_services(m, install_dir));
        let tasks = s.spawn(|| scan_scheduled_tasks(m, install_dir));
        let firewall = s.spawn(|| scan_firewall(m, install_dir));
        for h in [types, com, services, tasks, firewall] {
            out.extend(h.join().unwrap_or_default());
        }
    });
    out
}

// ------------------------------------------------- file associations

/// Keys under `Classes` that are Windows' own, never a program's file type.
const SPECIAL_CLASSES: &[&str] = &[
    "*",
    "clsid",
    "interface",
    "typelib",
    "appid",
    "applications",
    "directory",
    "folder",
    "drive",
    "allfilesystemobjects",
    "systemfileassociations",
    "wow6432node",
    "mime",
    "unknown",
    "exefile",
    "dllfile",
    "lnkfile",
    "batfile",
    "cmdfile",
    "comfile",
    "inifile",
    "regfile",
    "txtfile",
    "htmlfile",
    "http",
    "https",
    "mailto",
    "ms-settings",
    "network",
    "printers",
    "local settings",
    "media type",
    "protocols",
    "component categories",
    "installer",
    "msi.package",
    "msi.patch",
    "drivefile",
    "desktopbackground",
    "launchinfo",
    "kindmap",
];

const CLASSES: &str = r"SOFTWARE\Classes";

/// Default value of a subkey, if it exists.
fn sub_default(k: &RegKey, path: &str) -> Option<String> {
    k.open_subkey_with_flags(path, KEY_READ | KEY_WOW64_64KEY)
        .ok()
        .and_then(|s| get_str(&s, ""))
}

/// "C:\\x\\y.exe,0" -> "C:\\x\\y.exe" (icon paths carry a resource index).
fn strip_icon_index(icon: &str) -> &str {
    match icon.rsplit_once(',') {
        Some((path, idx))
            if idx
                .trim()
                .trim_start_matches('-')
                .chars()
                .all(|c| c.is_ascii_digit()) =>
        {
            path
        }
        _ => icon,
    }
}

/// True if `command` runs a file that exists outside the app's folder, i.e.
/// it belongs to something else that is still there. Unclear commands
/// count as in use, to stay on the safe side.
fn runs_something_else(command: &str, dir: Option<&Path>) -> bool {
    let root = std::env::var("SystemRoot").ok();
    match cmdline::target_file(strip_icon_index(command.trim()).trim(), root.as_deref()) {
        Some(file) => Path::new(&file).exists() && !points_into(&file, dir),
        None => true,
    }
}

/// File types (ProgIDs) registered by the app, and the extensions that
/// point to them.
fn scan_file_types(m: &AppMatcher, install_dir: Option<&Path>) -> Vec<Leftover> {
    let mut out = Vec::new();
    let mut progids: HashSet<String> = HashSet::new();
    let mut extensions: Vec<(RegPath, RegKey, Vec<String>)> = Vec::new();
    for hive in [Hive::CurrentUser, Hive::LocalMachine] {
        let classes = RegPath::new(hive, CLASSES);
        let Ok(ck) = open(&classes) else { continue };
        let names: Vec<String> = ck.enum_keys().flatten().collect();
        for name in names
            .iter()
            .filter(|n| !n.starts_with('.') && !n.starts_with('{'))
        {
            if SPECIAL_CLASSES.contains(&name.to_ascii_lowercase().as_str()) {
                continue;
            }
            let command = sub_default(&ck, &format!(r"{name}\shell\open\command"));
            let icon = sub_default(&ck, &format!(r"{name}\DefaultIcon"));
            let values = [command.as_deref(), icon.as_deref()];
            let (confidence, reason) =
                if values.iter().flatten().any(|v| points_into(v, install_dir)) {
                    (Confidence::High, "file type that opens with the app")
                } else if (m.is_app_name(name.split('.').next().unwrap_or(name))
                    || m.is_app_name(name))
                    && !values
                        .iter()
                        .flatten()
                        .any(|v| runs_something_else(v, install_dir))
                {
                    (Confidence::Medium, "file type named after the app")
                } else {
                    continue;
                };
            progids.insert(name.to_ascii_lowercase());
            out.push(key_leftover(classes.join(name), confidence, reason));
        }
        extensions.push((classes, ck, names));
    }
    if progids.is_empty() {
        return out;
    }
    // Extensions are never removed (other programs may use them); only
    // their links to the app's file types are.
    for (classes, ck, names) in &extensions {
        for ext in names.iter().filter(|n| n.starts_with('.')) {
            let Ok(ek) = ck.open_subkey_with_flags(ext, KEY_READ | KEY_WOW64_64KEY) else {
                continue;
            };
            if get_str(&ek, "").is_some_and(|d| progids.contains(&d.to_ascii_lowercase())) {
                out.push(Leftover {
                    target: Target::RegValue {
                        key: classes.join(ext),
                        value: String::new(),
                    },
                    confidence: Confidence::Medium,
                    reason: format!("makes {ext} files open with the app"),
                    size: None,
                    owner: None,
                });
            }
            let Ok(owp) = ek.open_subkey_with_flags("OpenWithProgids", KEY_READ | KEY_WOW64_64KEY)
            else {
                continue;
            };
            for (value, _) in owp.enum_values().flatten() {
                if progids.contains(&value.to_ascii_lowercase()) {
                    out.push(Leftover {
                        target: Target::RegValue {
                            key: classes.join(&format!(r"{ext}\OpenWithProgids")),
                            value,
                        },
                        confidence: Confidence::High,
                        reason: format!("offers the app in \"Open with\" for {ext} files"),
                        size: None,
                        owner: None,
                    });
                }
            }
        }
    }
    out
}

/// Where Explorer looks for shell extension handlers.
const HANDLER_PARENTS: &[&str] = &[
    "*",
    "Directory",
    r"Directory\Background",
    "Folder",
    "Drive",
    "AllFilesystemObjects",
];
const HANDLER_KINDS: &[&str] = &[
    "ContextMenuHandlers",
    "DragDropHandlers",
    "PropertySheetHandlers",
    "CopyHookHandlers",
];

fn clsid_exists(clsid: &str) -> bool {
    [Hive::LocalMachine, Hive::CurrentUser]
        .into_iter()
        .any(|h| {
            open(&RegPath::new(h, format!(r"{CLASSES}\CLSID\{clsid}"))).is_ok()
                || open(&RegPath::new(
                    h,
                    format!(r"SOFTWARE\WOW6432Node\Classes\CLSID\{clsid}"),
                ))
                .is_ok()
        })
}

/// COM components whose code lives in the app's folder, and the
/// right-click menu and other Explorer handlers that load them.
fn scan_com_and_shell(m: &AppMatcher, install_dir: Option<&Path>) -> Vec<Leftover> {
    let mut out = Vec::new();
    let mut clsids: HashSet<String> = HashSet::new();
    if install_dir.is_some() {
        for hive in [Hive::CurrentUser, Hive::LocalMachine] {
            for base in [
                format!(r"{CLASSES}\CLSID"),
                r"SOFTWARE\WOW6432Node\Classes\CLSID".to_string(),
            ] {
                let parent = RegPath::new(hive, base);
                let Ok(k) = open(&parent) else { continue };
                for guid in k.enum_keys().flatten() {
                    let ours = ["InprocServer32", "LocalServer32"].iter().any(|server| {
                        sub_default(&k, &format!(r"{guid}\{server}"))
                            .is_some_and(|v| points_into(&v, install_dir))
                    });
                    if ours {
                        clsids.insert(guid.to_ascii_lowercase());
                        out.push(key_leftover(
                            parent.join(&guid),
                            Confidence::High,
                            "COM component whose code is in the app's folder",
                        ));
                    }
                }
            }
        }
    }
    for hive in [Hive::CurrentUser, Hive::LocalMachine] {
        for parent in HANDLER_PARENTS {
            for kind in HANDLER_KINDS {
                let base = RegPath::new(hive, format!(r"{CLASSES}\{parent}\shellex\{kind}"));
                let Ok(k) = open(&base) else { continue };
                for name in k.enum_keys().flatten() {
                    let clsid = if name.starts_with('{') {
                        Some(name.clone())
                    } else {
                        sub_default(&k, &name)
                    };
                    let Some(clsid) = clsid.filter(|c| c.starts_with('{')) else {
                        continue;
                    };
                    let (confidence, reason) = if clsids.contains(&clsid.to_ascii_lowercase()) {
                        (Confidence::High, "adds the app to Explorer's menus")
                    } else if m.is_app_name(&name) && !clsid_exists(&clsid) {
                        (
                            Confidence::Medium,
                            "Explorer menu entry named after the app, whose component is gone",
                        )
                    } else {
                        continue;
                    };
                    out.push(key_leftover(base.join(&name), confidence, reason));
                }
            }
        }
        let approved = RegPath::new(
            hive,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Shell Extensions\Approved",
        );
        if let Ok(k) = open(&approved) {
            for (value, _) in k.enum_values().flatten() {
                if clsids.contains(&value.to_ascii_lowercase()) {
                    out.push(Leftover {
                        target: Target::RegValue {
                            key: approved.clone(),
                            value,
                        },
                        confidence: Confidence::High,
                        reason: "approves the app's Explorer extension".into(),
                        size: None,
                        owner: None,
                    });
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------- services

const SERVICES: &str = r"SYSTEM\CurrentControlSet\Services";

/// Windows services (and drivers) that run the app's code.
fn scan_services(m: &AppMatcher, install_dir: Option<&Path>) -> Vec<Leftover> {
    let mut out = Vec::new();
    let base = RegPath::new(Hive::LocalMachine, SERVICES);
    let Ok(k) = open(&base) else { return out };
    let root = std::env::var("SystemRoot").ok();
    for name in k.enum_keys().flatten() {
        let Ok(sk) = k.open_subkey_with_flags(&name, KEY_READ | KEY_WOW64_64KEY) else {
            continue;
        };
        let Some(image) = get_str(&sk, "ImagePath") else {
            continue;
        };
        let dll = sk
            .open_subkey_with_flags("Parameters", KEY_READ | KEY_WOW64_64KEY)
            .ok()
            .and_then(|p| get_str(&p, "ServiceDll"));
        let in_dir = points_into(&image, install_dir)
            || dll.as_deref().is_some_and(|d| points_into(d, install_dir));
        let named =
            m.is_app_name(&name) || get_str(&sk, "DisplayName").is_some_and(|d| m.is_app_name(&d));
        let file_gone =
            cmdline::target_file(&image, root.as_deref()).is_some_and(|f| !Path::new(&f).exists());
        let (confidence, reason) = if in_dir {
            (Confidence::High, "Windows service that runs the app's code")
        } else if named && file_gone {
            (
                Confidence::Medium,
                "Windows service named after the app, whose program file is gone",
            )
        } else {
            continue;
        };
        out.push(Leftover {
            target: Target::Service {
                key: base.join(&name),
                name,
            },
            confidence,
            reason: reason.into(),
            size: None,
            owner: None,
        });
    }
    out
}

fn sc(args: &[&str]) -> Result<std::process::Output> {
    std::process::Command::new("sc.exe")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .context("starting sc.exe")
}

/// Stop a service and remove it through the Service Control Manager. The
/// caller has already backed up its registry key.
pub fn delete_service(name: &str, key: &RegPath) -> Result<()> {
    if sc(&["stop", name]).is_ok_and(|o| o.status.success()) {
        // Give it up to 15 seconds to stop.
        for _ in 0..30 {
            let stopped = sc(&["query", name])
                .map(|o| String::from_utf8_lossy(&o.stdout).contains("STOPPED"))
                .unwrap_or(true);
            if stopped {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }
    let out = sc(&["delete", name])?;
    if out.status.success() {
        return Ok(());
    }
    // Windows no longer knows the service, but its key is still there.
    if open(key).is_ok() {
        return delete_registry_key(key);
    }
    let msg = String::from_utf8_lossy(&out.stdout);
    bail!(
        "could not delete service {name}: {}",
        msg.lines()
            .map(str::trim)
            .rfind(|l| !l.is_empty())
            .unwrap_or("unknown error")
    )
}

fn split_key(key: &RegPath) -> Result<(RegPath, &str)> {
    let (parent, leaf) = key
        .path
        .rsplit_once('\\')
        .context("refusing to touch a top-level key")?;
    if !parent.contains('\\') && !parent.eq_ignore_ascii_case("SOFTWARE") {
        bail!("refusing to delete {key}: too close to the root of the registry");
    }
    Ok((RegPath::new(key.hive, parent), leaf))
}

fn long_name(key: &RegPath) -> String {
    let hive = match key.hive {
        Hive::LocalMachine => "HKEY_LOCAL_MACHINE",
        Hive::CurrentUser => "HKEY_CURRENT_USER",
    };
    format!("{hive}\\{}", key.path)
}

fn reg_exe(args: &[&std::ffi::OsStr]) -> Result<()> {
    let out = std::process::Command::new("reg.exe")
        .args(args)
        .output()
        .context("starting reg.exe")?;
    if !out.status.success() {
        bail!(
            "reg.exe failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

pub fn export_registry(key: &RegPath, dest: &Path) -> Result<()> {
    let name = long_name(key);
    reg_exe(&[
        "export".as_ref(),
        name.as_ref(),
        dest.as_os_str(),
        "/y".as_ref(),
        "/reg:64".as_ref(),
    ])
    .with_context(|| format!("backing up {key}"))
}

pub fn import_registry(file: &Path) -> Result<()> {
    reg_exe(&["import".as_ref(), file.as_os_str(), "/reg:64".as_ref()])
        .with_context(|| format!("restoring {}", file.display()))
}

pub fn delete_registry_key(key: &RegPath) -> Result<()> {
    let (parent, leaf) = split_key(key)?;
    let pk = root(parent.hive)
        .open_subkey_with_flags(&parent.path, KEY_ALL_ACCESS | KEY_WOW64_64KEY)
        .with_context(|| format!("opening {parent} for writing"))?;
    pk.delete_subkey_all(leaf)
        .with_context(|| format!("deleting {key}"))
}

pub fn delete_registry_value(key: &RegPath, value: &str) -> Result<()> {
    let k = root(key.hive)
        .open_subkey_with_flags(&key.path, KEY_SET_VALUE | KEY_WOW64_64KEY)
        .with_context(|| format!("opening {key} for writing"))?;
    k.delete_value(value)
        .with_context(|| format!("deleting value {value} of {key}"))
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Ask Windows for a System Restore point, as Windows' own tools do before
/// changing installed software. Needs administrator rights and System
/// Protection turned on for the system drive.
pub fn create_restore_point(description: &str) -> Result<RestorePoint> {
    // Restore point descriptions are limited to 64 characters.
    let desc: String = description
        .chars()
        .take(60)
        .collect::<String>()
        .replace('\'', "''");
    let script = format!(
        "$ErrorActionPreference = 'Stop'; \
         Checkpoint-Computer -Description '{desc}' -RestorePointType APPLICATION_UNINSTALL \
         -WarningVariable w -WarningAction SilentlyContinue; \
         if ($w) {{ 'SKIPPED: ' + $w[0] }} else {{ 'CREATED' }}"
    );
    // Checkpoint-Computer exists in Windows PowerShell (powershell.exe), not in PowerShell 7.
    let out = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .context("starting PowerShell")?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let reason = stderr
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("unknown error");
        bail!("Windows could not create a restore point: {reason}");
    }
    match stdout.lines().map(str::trim).find(|l| !l.is_empty()) {
        Some(l) if l.starts_with("SKIPPED: ") => {
            Ok(RestorePoint::Skipped(l["SKIPPED: ".len()..].to_string()))
        }
        _ => Ok(RestorePoint::Created),
    }
}

fn process_image(pid: u32) -> Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: plain Win32 calls; the handle is closed before returning and
    // the buffer length is passed in and out as the API requires.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            bail!("cannot look at process {pid}; restarting Ferrosweep as administrator may help");
        }
        let mut buf = vec![0u16; 32_768];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        if ok == 0 {
            bail!("cannot find the program file of process {pid}");
        }
        Ok(PathBuf::from(std::ffi::OsString::from_wide(
            &buf[..len as usize],
        )))
    }
}

/// Wait for the user to click a window anywhere on screen and return the
/// program file of the process that owns it. `None` if Esc is pressed or
/// nothing is clicked within `timeout`. Clicks on Ferrosweep's own windows
/// are ignored.
pub fn pick_window_program(timeout: std::time::Duration) -> Result<Option<PathBuf>> {
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetAncestor, GetCursorPos, GetWindowThreadProcessId, WindowFromPoint, GA_ROOT,
    };
    // SAFETY: GetAsyncKeyState only reads key state.
    let is_down = |vk: u16| unsafe { GetAsyncKeyState(i32::from(vk)) } as u16 & 0x8000 != 0;
    let start = Instant::now();
    // Let go of the click that started picking first.
    while is_down(VK_LBUTTON) {
        if start.elapsed() > timeout {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let own_pid = std::process::id();
    loop {
        if is_down(VK_ESCAPE) || start.elapsed() > timeout {
            return Ok(None);
        }
        if is_down(VK_LBUTTON) {
            let mut pid = 0u32;
            // SAFETY: out-pointers to valid locals; the window handle is
            // only passed back to Win32.
            unsafe {
                let mut pt = POINT { x: 0, y: 0 };
                if GetCursorPos(&mut pt) != 0 {
                    let hwnd = WindowFromPoint(pt);
                    if !hwnd.is_null() {
                        GetWindowThreadProcessId(GetAncestor(hwnd, GA_ROOT), &mut pid);
                    }
                }
            }
            if pid != 0 && pid != own_pid {
                return process_image(pid).map(Some);
            }
            while is_down(VK_LBUTTON) {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

// --------------------------------------------- single registry values

/// Save one registry value to a `.reg` file that restores just that value.
pub fn export_registry_value(key: &RegPath, value: &str, dest: &Path) -> Result<()> {
    let raw = open(key)
        .and_then(|k| k.get_raw_value(value))
        .with_context(|| format!("reading value {value:?} of {key}"))?;
    let text = winfmt::reg_value_file(&long_name(key), value, raw.vtype as u32, &raw.bytes);
    std::fs::write(dest, winfmt::utf16_file(&text))
        .with_context(|| format!("writing {}", dest.display()))
}

// ---------------------------------------------------- scheduled tasks

/// Where Task Scheduler keeps task definitions (one XML file per task).
fn tasks_folder() -> Option<PathBuf> {
    std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join(r"System32\Tasks"))
}

/// Every task definition, as (task path, parsed definition). Windows' own
/// tasks (the `\Microsoft` folder) are skipped. Reading needs
/// administrator rights for tasks of other users and the system.
pub fn scheduled_tasks() -> Vec<(String, winfmt::TaskInfo)> {
    let Some(root) = tasks_folder() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in walkdir::WalkDir::new(&root)
        .min_depth(1)
        .into_iter()
        .filter_entry(|e| {
            !(e.depth() == 1
                && e.file_type().is_dir()
                && e.file_name().eq_ignore_ascii_case("Microsoft"))
        })
        .flatten()
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(&root) else {
            continue;
        };
        let Ok(bytes) = std::fs::read(entry.path()) else {
            continue;
        };
        let path = format!("\\{}", rel.to_string_lossy().replace('/', "\\"));
        out.push((path, winfmt::parse_task_xml(&winfmt::decode_text(&bytes))));
    }
    out
}

/// Tasks that run the app's programs, or are named after it and run a
/// program that is gone.
fn scan_scheduled_tasks(m: &AppMatcher, install_dir: Option<&Path>) -> Vec<Leftover> {
    let root = std::env::var("SystemRoot").ok();
    let mut out = Vec::new();
    for (path, task) in scheduled_tasks() {
        if task.actions.is_empty() {
            continue;
        }
        let runs_app = task
            .actions
            .iter()
            .any(|(cmd, _)| points_into(cmd, install_dir));
        let named = path
            .split('\\')
            .filter(|p| !p.is_empty())
            .any(|p| m.is_app_name(p));
        let all_gone = task.actions.iter().all(|(cmd, _)| {
            cmdline::target_file(cmd, root.as_deref()).is_some_and(|f| !Path::new(&f).exists())
        });
        let (confidence, reason) = if runs_app {
            (
                Confidence::High,
                "scheduled task that runs the app's program",
            )
        } else if named && all_gone {
            (
                Confidence::Medium,
                "scheduled task named after the app, whose program is gone",
            )
        } else {
            continue;
        };
        out.push(Leftover {
            target: Target::ScheduledTask { path },
            confidence,
            reason: reason.into(),
            size: None,
            owner: None,
        });
    }
    out
}

fn schtasks(args: &[&str]) -> Result<()> {
    let out = std::process::Command::new("schtasks.exe")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .context("starting schtasks.exe")?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        bail!(
            "schtasks failed: {}",
            text.lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("unknown error")
        );
    }
    Ok(())
}

/// Save a task's definition (its XML file, exactly as Windows stores it).
pub fn export_task(path: &str, dest: &Path) -> Result<()> {
    let root = tasks_folder().context("SystemRoot is not set")?;
    let file = root.join(path.trim_start_matches('\\'));
    std::fs::copy(&file, dest).with_context(|| format!("saving task {path}"))?;
    Ok(())
}

pub fn delete_task(path: &str) -> Result<()> {
    schtasks(&["/Delete", "/TN", path, "/F"]).with_context(|| format!("deleting task {path}"))
}

pub fn import_task(path: &str, file: &Path) -> Result<()> {
    let file = file.to_string_lossy();
    schtasks(&["/Create", "/TN", path, "/XML", &file, "/F"])
        .with_context(|| format!("restoring task {path}"))
}

pub fn set_task_enabled(path: &str, enabled: bool) -> Result<()> {
    schtasks(&[
        "/Change",
        "/TN",
        path,
        if enabled { "/ENABLE" } else { "/DISABLE" },
    ])
}

// ----------------------------------------------------- firewall rules

const FIREWALL_RULES: &str =
    r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules";

pub fn firewall_rules_key() -> RegPath {
    RegPath::new(Hive::LocalMachine, FIREWALL_RULES)
}

/// Firewall rules for the app's programs, or named after it for a program
/// that is gone.
fn scan_firewall(m: &AppMatcher, install_dir: Option<&Path>) -> Vec<Leftover> {
    let mut out = Vec::new();
    let Ok(k) = open(&firewall_rules_key()) else {
        return out;
    };
    for (id, _) in k.enum_values().flatten() {
        let Some(data) = get_str(&k, &id) else {
            continue;
        };
        let rule = winfmt::parse_firewall_rule(&data);
        let Some(app) = rule.app.as_deref() else {
            continue;
        };
        let app_path = cmdline::expand_env(app);
        let (confidence, reason) = if points_into(&app_path, install_dir) {
            (Confidence::High, "firewall rule for the app's program")
        } else if m.is_app_name(&rule.name) && !Path::new(&app_path).exists() {
            (
                Confidence::Medium,
                "firewall rule named after the app, whose program is gone",
            )
        } else {
            continue;
        };
        out.push(Leftover {
            target: Target::FirewallRule {
                id,
                name: rule.name,
            },
            confidence,
            reason: reason.into(),
            size: None,
            owner: None,
        });
    }
    out
}

/// Remove a rule through Windows Firewall, so it stops applying at once.
pub fn delete_firewall_rule(id: &str) -> Result<()> {
    let script = format!(
        "$ErrorActionPreference = 'Stop'; Remove-NetFirewallRule -Name '{}'",
        id.replace('\'', "''")
    );
    let ok = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .is_ok_and(|o| o.status.success());
    if ok {
        return Ok(());
    }
    // The firewall does not know the rule (or PowerShell failed): remove
    // its stored definition directly.
    delete_registry_value(&firewall_rules_key(), id)
}

// ------------------------------------------------------ startup manager

fn startup_file(command: &str) -> (Option<String>, bool) {
    let root = std::env::var("SystemRoot").ok();
    let file = cmdline::target_file(command, root.as_deref());
    let missing = file.as_deref().is_some_and(|f| !Path::new(f).exists());
    (file, missing)
}

fn approved_enabled(entry: &startup::Entry) -> bool {
    let Some((key, value)) = entry.approved_switch() else {
        return true;
    };
    open(&key)
        .and_then(|k| k.get_raw_value(&value))
        .map(|v| winfmt::approved_is_enabled(&v.bytes))
        .unwrap_or(true)
}

/// Everything that starts with Windows.
pub fn list_startup() -> Result<Vec<startup::Entry>> {
    let mut out = Vec::new();
    let run = r"SOFTWARE\Microsoft\Windows\CurrentVersion";
    let wow = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion";
    let keys = [
        (Hive::CurrentUser, run, false),
        (Hive::LocalMachine, run, false),
        (Hive::LocalMachine, wow, false),
        (Hive::CurrentUser, run, true),
        (Hive::LocalMachine, run, true),
        (Hive::LocalMachine, wow, true),
    ];
    for (hive, base, once) in keys {
        let key = RegPath::new(
            hive,
            format!(r"{base}\{}", if once { "RunOnce" } else { "Run" }),
        );
        let Ok(k) = open(&key) else { continue };
        for (value, _) in k.enum_values().flatten() {
            let command = get_str(&k, &value).unwrap_or_default();
            let (file, missing) = startup_file(&command);
            let mut e = startup::Entry {
                name: if value.is_empty() {
                    "(default)".into()
                } else {
                    value.clone()
                },
                command,
                source: startup::Source::Registry {
                    key: key.clone(),
                    value,
                    once,
                },
                enabled: true,
                file,
                missing,
            };
            e.enabled = approved_enabled(&e);
            out.push(e);
        }
    }

    let folder = r"Microsoft\Windows\Start Menu\Programs\Startup";
    let folders = [
        (env_path("APPDATA").map(|p| p.join(folder)), false),
        (env_path("ProgramData").map(|p| p.join(folder)), true),
    ];
    for (dir, all_users) in folders {
        let Some(dir) = dir else { continue };
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for f in entries.flatten() {
            let path = f.path();
            let name = f.file_name().to_string_lossy().into_owned();
            if !path.is_file() || name.eq_ignore_ascii_case("desktop.ini") {
                continue;
            }
            let mut e = startup::Entry {
                name: path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or(name),
                command: path.display().to_string(),
                source: startup::Source::Folder {
                    path: path.clone(),
                    all_users,
                },
                enabled: true,
                file: Some(path.display().to_string()),
                missing: false,
            };
            e.enabled = approved_enabled(&e);
            out.push(e);
        }
    }

    for (path, task) in scheduled_tasks().into_iter().filter(|(_, t)| t.at_startup) {
        let Some((cmd, args)) = task.actions.first() else {
            continue;
        };
        let (file, missing) = startup_file(cmd);
        out.push(startup::Entry {
            name: path.rsplit('\\').next().unwrap_or(&path).to_string(),
            command: format!("{cmd} {args}").trim().to_string(),
            source: startup::Source::Task { path },
            enabled: task.enabled,
            file,
            missing,
        });
    }

    // Third-party services that start automatically (or were switched off here).
    let services = RegPath::new(Hive::LocalMachine, SERVICES);
    if let Ok(k) = open(&services) {
        let windows = std::env::var("SystemRoot")
            .unwrap_or_default()
            .to_lowercase();
        for name in k.enum_keys().flatten() {
            let Ok(sk) = k.open_subkey_with_flags(&name, KEY_READ | KEY_WOW64_64KEY) else {
                continue;
            };
            let start = get_u32(&sk, "Start");
            let kind = get_u32(&sk, "Type").unwrap_or(0);
            if !matches!(start, Some(2) | Some(4)) || kind & 0x30 == 0 {
                continue;
            }
            let Some(image) = get_str(&sk, "ImagePath") else {
                continue;
            };
            let (file, missing) = startup_file(&image);
            let Some(f) = file.as_deref() else { continue };
            if !windows.is_empty() && f.to_lowercase().starts_with(&windows) {
                continue;
            }
            let display = get_str(&sk, "DisplayName").filter(|d| !d.starts_with('@'));
            out.push(startup::Entry {
                name: display.unwrap_or_else(|| name.clone()),
                command: image,
                source: startup::Source::Service { name },
                enabled: start == Some(2),
                file,
                missing,
            });
        }
    }
    out.sort_by_key(|e| e.name.to_lowercase());
    Ok(out)
}

/// Turn a start-up entry on or off, the way Task Manager does for registry
/// and folder entries.
pub fn set_startup_enabled(entry: &startup::Entry, enabled: bool) -> Result<()> {
    match &entry.source {
        startup::Source::Task { path } => set_task_enabled(path, enabled),
        startup::Source::Service { name } => {
            let out = std::process::Command::new("sc.exe")
                .args([
                    "config",
                    name,
                    "start=",
                    if enabled { "auto" } else { "disabled" },
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .context("starting sc.exe")?;
            if !out.status.success() {
                bail!("could not change service {name}; this needs administrator rights");
            }
            Ok(())
        }
        _ => {
            let (key, value) = entry
                .approved_switch()
                .context("this entry cannot be switched off; remove it instead")?;
            let (k, _) = root(key.hive)
                .create_subkey_with_flags(&key.path, KEY_ALL_ACCESS | KEY_WOW64_64KEY)
                .with_context(|| {
                    format!("opening {key} (entries for all users need administrator rights)")
                })?;
            let bytes = winfmt::approved_value(enabled, winfmt::filetime_now());
            k.set_raw_value(
                &value,
                &winreg::RegValue {
                    bytes,
                    vtype: REG_BINARY,
                },
            )
            .with_context(|| format!("writing {key}"))
        }
    }
}

// ------------------------------------------------------- program icons

/// Turn an icon handle into RGBA pixels. Icons without an alpha channel
/// (older ones) get their transparency from the icon's mask.
fn icon_pixels(
    hicon: windows_sys::Win32::UI::WindowsAndMessaging::HICON,
) -> Option<crate::model::Icon> {
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetIconInfo, ICONINFO};
    // SAFETY: every structure is zeroed and sized as the API expects, the
    // pixel buffers match the requested size, and every GDI object created
    // here is released before returning.
    unsafe {
        let mut info: ICONINFO = std::mem::zeroed();
        if GetIconInfo(hicon, &mut info) == 0 {
            return None;
        }
        let release = |info: &ICONINFO| {
            if !info.hbmColor.is_null() {
                DeleteObject(info.hbmColor);
            }
            if !info.hbmMask.is_null() {
                DeleteObject(info.hbmMask);
            }
        };
        if info.hbmColor.is_null() {
            // Black-and-white icon: not worth showing.
            release(&info);
            return None;
        }
        let mut bm: BITMAP = std::mem::zeroed();
        GetObjectW(
            info.hbmColor,
            std::mem::size_of::<BITMAP>() as i32,
            (&mut bm as *mut BITMAP).cast(),
        );
        let (w, h) = (bm.bmWidth, bm.bmHeight);
        if w <= 0 || h <= 0 || w > 256 || h > 256 {
            release(&info);
            return None;
        }
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        let read = |bitmap: HBITMAP| -> Vec<u8> {
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down rows
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            };
            let mut buf = vec![0u8; (w * h * 4) as usize];
            GetDIBits(
                dc,
                bitmap,
                0,
                h as u32,
                buf.as_mut_ptr().cast(),
                &mut bi,
                DIB_RGB_COLORS,
            );
            buf
        };
        let mut px = read(info.hbmColor);
        if px.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
            // No alpha channel: the mask is white where the icon is transparent.
            let mask = read(info.hbmMask);
            for (p, m) in px
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(mask.as_chunks::<4>().0)
            {
                p[3] = if m[0] == 0 { 255 } else { 0 };
            }
        }
        DeleteDC(dc);
        release(&info);
        for p in px.as_chunks_mut::<4>().0 {
            p.swap(0, 2); // BGRA -> RGBA
        }
        Some(crate::model::Icon {
            width: w as u32,
            height: h as u32,
            rgba: px,
        })
    }
}

/// Load the icon at `index` of a file (`.exe`, `.dll` or `.ico`).
fn load_icon(path: &str, index: i32, size: u32) -> Option<crate::model::Icon> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, PrivateExtractIconsW, HICON};
    if !Path::new(path).is_file() {
        return None;
    }
    let wide: Vec<u16> = std::ffi::OsStr::new(path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut hicon: HICON = std::ptr::null_mut();
    let mut id = 0u32;
    // SAFETY: `wide` is NUL-terminated; one icon handle is requested and
    // destroyed after use.
    unsafe {
        let n = PrivateExtractIconsW(
            wide.as_ptr(),
            index,
            size as i32,
            size as i32,
            &mut hicon,
            &mut id,
            1,
            0,
        );
        if n == 0 || n == u32::MAX || hicon.is_null() {
            return None;
        }
        let icon = icon_pixels(hicon);
        DestroyIcon(hicon);
        icon
    }
}

/// The program's icon, from (in order) the icon it registered, Windows
/// Installer's record of it, or an .exe named after it in its folder.
/// A Store app's logo (a PNG inside its package folder).
fn store_logo(pkg: &crate::model::StorePackage) -> Option<crate::model::Icon> {
    let logo = pkg.logo.as_ref()?;
    let dir = logo.parent()?;
    let files: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let file = dir.join(crate::store::pick_logo(logo, &files)?);
    let img = image::open(&file).ok()?.into_rgba8();
    Some(crate::model::Icon {
        width: img.width(),
        height: img.height(),
        rgba: img.into_raw(),
    })
}

pub fn app_icon(app: &InstalledApp, size: u32) -> Option<crate::model::Icon> {
    if let Some(pkg) = &app.store {
        return store_logo(pkg);
    }
    let mut specs: Vec<String> = app.display_icon.iter().cloned().collect();
    if let Some(packed) = winfmt::msi_packed_guid(&app.id) {
        for (hive, base) in [
            (Hive::LocalMachine, r"SOFTWARE\Classes\Installer\Products"),
            (Hive::CurrentUser, r"SOFTWARE\Microsoft\Installer\Products"),
        ] {
            if let Ok(k) = open(&RegPath::new(hive, format!(r"{base}\{packed}"))) {
                specs.extend(get_str(&k, "ProductIcon"));
            }
        }
    }
    for spec in &specs {
        if let Some((path, index)) = winfmt::parse_icon_spec(spec) {
            if let Some(icon) = load_icon(&path, index, size) {
                return Some(icon);
            }
        }
    }
    let m = AppMatcher::new(app);
    let dir = app.install_location.as_ref()?;
    let exe = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                && p.file_stem()
                    .is_some_and(|s| m.is_app_name(&s.to_string_lossy()))
        })?;
    load_icon(&exe.to_string_lossy(), 0, size)
}
