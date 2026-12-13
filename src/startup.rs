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
