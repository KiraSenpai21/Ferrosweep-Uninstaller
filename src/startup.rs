//! Programs that start with Windows: registry `Run` entries, Startup
//! folders, log-on and boot scheduled tasks and third-party services.

use crate::model::{Confidence, Hive, Leftover, RegPath, Target};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Where Windows keeps the on/off switches shown in Task Manager's Startup tab.
pub const APPROVED: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    /// A value under a `Run` or `RunOnce` key.
    Registry {
        key: RegPath,
        value: String,
        once: bool,
    },
    /// A file in a Startup folder.
    Folder { path: PathBuf, all_users: bool },
    /// A scheduled task that runs at log-on or when Windows starts.
    Task { path: String },
    /// A third-party service that starts automatically.
    Service { name: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub command: String,
    pub source: Source,
    pub enabled: bool,
    /// The program file it starts, when that can be worked out.
    pub file: Option<String>,
    /// That file no longer exists, so the entry does nothing but slow
    /// start-up down (or show an error).
    pub missing: bool,
}

impl Entry {
    /// Where the entry lives, in words.
    pub fn location(&self) -> String {
        match &self.source {
            Source::Registry { key, once, .. } => {
                let who = match key.hive {
                    Hive::CurrentUser => "this user",
                    Hive::LocalMachine => "all users",
                };
                let bits = if key.path.to_ascii_lowercase().contains("wow6432node") {
                    ", 32-bit"
                } else {
                    ""
                };
                let kind = if *once { "RunOnce" } else { "Run" };
                format!("Registry {kind} ({who}{bits})")
            }
            Source::Folder {
                all_users: false, ..
            } => "Startup folder (this user)".into(),
            Source::Folder {
                all_users: true, ..
            } => "Startup folder (all users)".into(),
            Source::Task { .. } => "Scheduled task".into(),
            Source::Service { .. } => "Service".into(),
        }
    }

    /// RunOnce entries run once and are gone; they have no on/off switch.
    pub fn can_toggle(&self) -> bool {
        !matches!(self.source, Source::Registry { once: true, .. })
    }

    /// Services are removed with their program, not from here.
    pub fn can_remove(&self) -> bool {
        !matches!(self.source, Source::Service { .. })
    }

    /// The entry as something the backup-and-remove machinery understands.
    pub fn as_leftover(&self) -> Option<Leftover> {
        let target = match &self.source {
            Source::Registry { key, value, .. } => Target::RegValue {
                key: key.clone(),
                value: value.clone(),
            },
            Source::Folder { path, .. } => Target::Path {
                path: path.clone(),
                is_dir: false,
            },
            Source::Task { path } => Target::ScheduledTask { path: path.clone() },
            Source::Service { .. } => return None,
        };
        Some(Leftover {
            target,
            confidence: Confidence::High,
            reason: format!("start-up entry \"{}\"", self.name),
            size: None,
            owner: None,
        })
    }

    /// The registry value holding this entry's Task Manager on/off switch.
    pub fn approved_switch(&self) -> Option<(RegPath, String)> {
        match &self.source {
            Source::Registry {
                key,
                value,
                once: false,
            } => {
                let sub = if key.path.to_ascii_lowercase().contains("wow6432node") {
                    "Run32"
                } else {
                    "Run"
                };
                Some((
                    RegPath::new(key.hive, format!(r"{APPROVED}\{sub}")),
                    value.clone(),
                ))
            }
            Source::Folder { path, all_users } => {
                let hive = if *all_users {
                    Hive::LocalMachine
                } else {
                    Hive::CurrentUser
                };
                let file = path.file_name()?.to_string_lossy().into_owned();
                Some((
                    RegPath::new(hive, format!(r"{APPROVED}\StartupFolder")),
                    file,
                ))
            }
            _ => None,
        }
    }
}

/// Never recommended: security software, drivers and hardware tools, cloud
/// sync, VPNs, input and accessibility tools, password managers. Turning
/// these off can leave a PC unprotected or a device not working as expected.
const KEEP: &[&str] = &[
    "securityhealth",
    "windowsdefender",
    "defender",
    "avast",
    "avg",
    "norton",
    "mcafee",
    "bitdefender",
    "kaspersky",
    "eset",
    "malwarebytes",
    "sophos",
    "trend micro",
    "webroot",
    "avira",
    "panda",
    "f-secure",
    "realtek",
    "nvidia",
    "amd",
    "radeon",
    "intel",
    "synaptics",
    "elan",
    "alps",
    "logitech",
    "razer",
    "corsair",
    "steelseries",
    "wacom",
    "dolby",
    "waves",
    "nahimic",
    "conexant",
    "idt",
    "thunderbolt",
    "onedrive",
    "dropbox",
    "google drive",
    "googledrivesync",
    "icloud",
    "box sync",
    "nextcloud",
    "backup",
    "vpn",
    "wireguard",
    "openvpn",
    "ctfmon",
    "keyboard",
    "touchpad",
    "accessibility",
    "narrator",
    "password",
    "bitwarden",
    "1password",
    "keepass",
    "lastpass",
];

/// What usually doesn't need to start with Windows, and why.
const SUGGEST: &[(&[&str], &str)] = &[
    (
        &["update", "updater", "adobearm", "jusched", "edgeupdate", "softwareupdate", "autoupdate"],
        "Checks for updates. The program does this itself when you open it.",
    ),
    (
        &[
            "steam", "epicgameslauncher", "epic games", "eadesktop", "ea app", "origin", "battle.net", "ubisoft",
            "upc.exe", "gog galaxy", "galaxyclient", "riotclient", "riot client", "rockstar", "launcher",
        ],
        "A game launcher. It starts when you open it, or when you start a game.",
    ),
    (
        &["discord", "spotify", "teams", "skype", "zoom", "slack", "whatsapp", "telegram", "messenger"],
        "A chat or media app. Starting it with Windows only makes start-up slower; open it when you need it.",
    ),
    (
        &[
            "ccxprocess", "creative cloud", "acrotray", "itunes", "ituneshelper", "quicktime", "cortana",
            "--no-startup-window", "helper", "tray",
        ],
        "A helper that keeps part of an app ready in the background. The app works without it.",
    ),
];

/// Why `e` could be switched off, if it is a good candidate. Only entries
/// that are on and can be switched off (not services, not RunOnce) are
/// considered; programs Ferrosweep doesn't recognise are left alone.
pub fn recommendation(e: &Entry) -> Option<&'static str> {
    if !e.enabled || !e.can_toggle() || matches!(e.source, Source::Service { .. }) {
        return None;
    }
    if e.missing {
        return Some("Its program no longer exists, so it does nothing but slow start-up down.");
    }
    let text = format!("{} {}", e.name, e.command).to_lowercase();
    if KEEP.iter().any(|k| text.contains(k)) {
        return None;
    }
    SUGGEST
        .iter()
        .find(|(words, _)| words.iter().any(|w| text.contains(w)))
        .map(|(_, why)| *why)
}

fn applied_file() -> PathBuf {
    crate::settings::config_dir().join("startup-recommendations.json")
}

/// The entries switched off by applying recommendations, so they can be
/// turned back on.
pub fn load_applied() -> Vec<Entry> {
    std::fs::read(applied_file())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Remember what applying recommendations switched off (an empty list
/// forgets it).
pub fn save_applied(entries: &[Entry]) -> anyhow::Result<()> {
    let path = applied_file();
    if entries.is_empty() {
        let _ = std::fs::remove_file(&path);
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, serde_json::to_vec_pretty(entries)?)?;
    Ok(())
}

/// Find entries by name: an exact (case-insensitive) match wins, otherwise
/// every entry whose name contains `query`.
pub fn find<'a>(entries: &'a [Entry], query: &str) -> Vec<&'a Entry> {
    let q = query.to_lowercase();
    let exact: Vec<&Entry> = entries
        .iter()
        .filter(|e| e.name.to_lowercase() == q)
        .collect();
    if !exact.is_empty() {
        return exact;
    }
    entries
        .iter()
        .filter(|e| e.name.to_lowercase().contains(&q))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg(hive: Hive, path: &str, once: bool) -> Entry {
        Entry {
            name: "Widgetron".into(),
            command: "w.exe".into(),
            source: Source::Registry {
                key: RegPath::new(hive, path),
                value: "WidgetronTray".into(),
                once,
            },
            enabled: true,
            file: None,
            missing: false,
        }
    }

    #[test]
    fn approved_switch_locations() {
        let e = reg(
            Hive::CurrentUser,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run",
            false,
        );
        let (key, value) = e.approved_switch().unwrap();
        assert_eq!(key.to_string(), format!(r"HKCU\{APPROVED}\Run"));
        assert_eq!(value, "WidgetronTray");

        let e = reg(
            Hive::LocalMachine,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run",
            false,
        );
        assert!(e.approved_switch().unwrap().0.path.ends_with(r"\Run32"));
        assert!(e.location().contains("32-bit"));

        let once = reg(
            Hive::CurrentUser,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\RunOnce",
            true,
        );
        assert!(once.approved_switch().is_none() && !once.can_toggle());

        let folder = Entry {
            source: Source::Folder {
                path: PathBuf::from("Startup/Widgetron.lnk"),
                all_users: true,
            },
            ..e.clone()
        };
        let (key, value) = folder.approved_switch().unwrap();
        assert_eq!(key.hive, Hive::LocalMachine);
        assert!(key.path.ends_with("StartupFolder"));
        assert_eq!(value, "Widgetron.lnk");
    }

    #[test]
    fn removal_targets() {
        let e = reg(
            Hive::CurrentUser,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run",
            false,
        );
        assert!(matches!(
            e.as_leftover().unwrap().target,
            Target::RegValue { .. }
        ));
        let svc = Entry {
            source: Source::Service {
                name: "WUpd".into(),
            },
            ..e
        };
        assert!(svc.as_leftover().is_none() && !svc.can_remove());
    }

    fn named(name: &str, command: &str) -> Entry {
        Entry {
            name: name.into(),
            command: command.into(),
            ..reg(Hive::CurrentUser, "x", false)
        }
    }

    #[test]
    fn recommends_what_need_not_start() {
        assert!(
            recommendation(&named("Steam", r#""C:\Steam\steam.exe" -silent"#))
                .unwrap()
                .contains("game launcher")
        );
        assert!(
            recommendation(&named("GoogleUpdate", "GoogleUpdate.exe /c"))
                .unwrap()
                .contains("updates")
        );
        assert!(recommendation(&named("Spotify", "Spotify.exe --autostart")).is_some());
        // Kept: security, drivers, sync.
        assert!(recommendation(&named("SecurityHealth", "SecurityHealthSystray.exe")).is_none());
        assert!(recommendation(&named(
            "RtkAudUService",
            r"C:\Windows\realtek\RtkAudUService64.exe"
        ))
        .is_none());
        assert!(recommendation(&named("OneDrive", "OneDrive.exe /background")).is_none());
        assert!(
            recommendation(&named("NVIDIA Update Helper", "nvupdate.exe")).is_none(),
            "keep wins over suggest"
        );
        // Programs it doesn't recognise aren't guessed at.
        assert!(recommendation(&named("Widgetron", "w.exe")).is_none());
        // Missing programs are always worth switching off.
        let mut gone = named("Widgetron", "w.exe");
        gone.missing = true;
        assert!(recommendation(&gone).unwrap().contains("no longer exists"));
        // Already off, RunOnce and services are left out.
        let mut off = named("Steam", "steam.exe");
        off.enabled = false;
        assert!(recommendation(&off).is_none());
        let once = Entry {
            name: "Steam".into(),
            ..reg(Hive::CurrentUser, "RunOnce", true)
        };
        assert!(recommendation(&once).is_none());
        let svc = Entry {
            source: Source::Service {
                name: "Steam Client Service".into(),
            },
            ..named("Steam Client Service", "steamservice.exe")
        };
        assert!(recommendation(&svc).is_none());
    }

    #[test]
    fn finding_by_name() {
        let mut a = reg(Hive::CurrentUser, "x", false);
        let mut b = a.clone();
        a.name = "Widgetron".into();
        b.name = "Widgetron Helper".into();
        let all = vec![a, b];
        assert_eq!(find(&all, "widgetron").len(), 1, "exact match wins");
        assert_eq!(find(&all, "widget").len(), 2);
        assert!(find(&all, "nothing").is_empty());
    }
}
