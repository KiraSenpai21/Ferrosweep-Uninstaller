//! Core data types shared by every part of the program.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;

/// A registry hive. Only the two hives that hold per-machine and per-user
/// software settings are ever touched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Hive {
    LocalMachine,
    CurrentUser,
}

impl Hive {
    pub fn short(self) -> &'static str {
        match self {
            Hive::LocalMachine => "HKLM",
            Hive::CurrentUser => "HKCU",
        }
    }
}

/// A registry key, always addressed through the 64-bit view
/// (32-bit keys are reached explicitly through `WOW6432Node`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RegPath {
    pub hive: Hive,
    pub path: String,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl RegPath {
    pub fn new(hive: Hive, path: impl Into<String>) -> Self {
        Self {
            hive,
            path: path.into(),
        }
    }

    pub fn join(&self, child: &str) -> Self {
        Self::new(self.hive, format!("{}\\{}", self.path, child))
    }

    /// True if `self` is `other` or lies underneath it.
    pub fn is_within(&self, other: &RegPath) -> bool {
        if self.hive != other.hive {
            return false;
        }
        let a = self.path.to_ascii_lowercase();
        let b = other.path.to_ascii_lowercase();
        a == b || a.starts_with(&format!("{b}\\"))
    }
}

impl fmt::Display for RegPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}\\{}", self.hive.short(), self.path)
    }
}

/// A program registered with Windows as installed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledApp {
    /// Name of the app's key under `...\CurrentVersion\Uninstall`.
    pub id: String,
    pub name: String,
    pub version: Option<String>,
    pub publisher: Option<String>,
    pub install_location: Option<PathBuf>,
    pub uninstall_string: Option<String>,
    pub quiet_uninstall_string: Option<String>,
    pub install_date: Option<String>,
    pub estimated_size_kb: Option<u64>,
    /// Icon path (`C:\...\app.exe,0`), used to guess a missing install folder.
    pub display_icon: Option<String>,
    /// Installed through Windows Installer (MSI).
    pub is_msi: bool,
    /// Hidden system component or an update to another product.
    pub is_system: bool,
    /// The key the entry was read from. `None` for forced (manual) scans
    /// and Microsoft Store apps.
    pub registry_key: Option<RegPath>,
    /// Set for Microsoft Store (MSIX/AppX) apps.
    #[serde(default)]
    pub store: Option<StorePackage>,
}

/// A Microsoft Store (MSIX/AppX) package. Windows installs these itself,
/// into the protected WindowsApps folder, and removes them as a whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorePackage {
    /// Unique per version and architecture
    /// (`Contoso.Widgetron_2.1.0.0_x64__8wekyb3d8bbwe`); used to remove it.
    pub full_name: String,
    /// Stable across versions (`Contoso.Widgetron_8wekyb3d8bbwe`); names the
    /// app's data folder under `%LOCALAPPDATA%\Packages`.
    pub family_name: String,
    /// Where Windows unpacked it (read-only, managed by Windows).
    pub install_dir: Option<PathBuf>,
    /// The app's logo picture, as the package names it (Windows stores
    /// several sizes next to it, e.g. `Logo.scale-100.png`).
    pub logo: Option<PathBuf>,
}

impl InstalledApp {
    /// A stand-in app for scanning traces of a program that is no longer
    /// registered (or whose uninstaller is broken).
    pub fn manual(name: &str, publisher: Option<&str>, install_location: Option<PathBuf>) -> Self {
        Self {
            id: String::new(),
            name: name.to_string(),
            version: None,
            publisher: publisher.map(str::to_string),
            install_location,
            uninstall_string: None,
            quiet_uninstall_string: None,
            install_date: None,
            estimated_size_kb: None,
            display_icon: None,
            is_msi: false,
            is_system: false,
            registry_key: None,
            store: None,
        }
    }
}

/// How sure we are that a leftover really belongs to the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Confidence {
    Low,
    Medium,
    High,
}

impl fmt::Display for Confidence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Confidence::Low => "low",
            Confidence::Medium => "medium",
            Confidence::High => "high",
        })
    }
}

/// A small picture (a program's icon): `width` × `height` pixels, four
/// bytes each (red, green, blue, alpha), row by row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Icon {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// What happened when asked for a System Restore point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestorePoint {
    Created,
    /// Windows declined, usually because one was made in the last 24 hours.
    Skipped(String),
}

/// How aggressive the leftover scan is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum, Serialize, Deserialize)]
pub enum ScanLevel {
    /// Only items that certainly belong to the app.
    Quick,
    /// Also items that very probably belong to it (default).
    Standard,
    /// Also loose matches. Review these carefully before removing.
    Deep,
}

impl ScanLevel {
    pub fn min_confidence(self) -> Confidence {
        match self {
            ScanLevel::Quick => Confidence::High,
            ScanLevel::Standard => Confidence::Medium,
            ScanLevel::Deep => Confidence::Low,
        }
    }
}

/// What a leftover points at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Target {
    Path {
        path: PathBuf,
        is_dir: bool,
    },
    RegKey(RegPath),
    RegValue {
        key: RegPath,
        value: String,
    },
    /// A Windows service, removed through the Service Control Manager.
    Service {
        name: String,
        key: RegPath,
    },
    /// A scheduled task, by its path in Task Scheduler (`\\Folder\\Name`).
    ScheduledTask {
        path: String,
    },
    /// A Windows Firewall rule: its id (the registry value name) and name.
    FirewallRule {
        id: String,
        name: String,
    },
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Target::Path { path, .. } => write!(f, "{}", path.display()),
            Target::RegKey(k) => write!(f, "{k}"),
            Target::RegValue { key, value } if value.is_empty() => {
                write!(f, "{key}  [value: (default)]")
            }
            Target::RegValue { key, value } => write!(f, "{key}  [value: {value}]"),
            Target::Service { name, key } => write!(f, "{name}  ({key})"),
            Target::ScheduledTask { path } => write!(f, "{path}"),
            Target::FirewallRule { id, name } => write!(f, "{name}  [rule {id}]"),
        }
    }
}

impl Target {
    pub fn kind_label(&self) -> &'static str {
        match self {
            Target::Path { is_dir: true, .. } => "folder",
            Target::Path { is_dir: false, .. } => "file",
            Target::RegKey(_) => "reg key",
            Target::RegValue { .. } => "reg value",
            Target::Service { .. } => "service",
            Target::ScheduledTask { .. } => "task",
            Target::FirewallRule { .. } => "firewall",
        }
    }
}

/// Something the app left behind.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Leftover {
    pub target: Target,
    pub confidence: Confidence,
    pub reason: String,
    /// Size on disk in bytes, for files and folders.
    pub size: Option<u64>,
    /// The program it belongs to, when several are cleaned up together.
    #[serde(default)]
    pub owner: Option<String>,
}
