//! Stand-ins for systems without a Windows registry.

use crate::cmdline::Command;
use crate::leftovers::ScanRoot;
use crate::matcher::AppMatcher;
use crate::model::{InstalledApp, Leftover, RegPath, RestorePoint};
use anyhow::{bail, Result};
use std::path::{Path, PathBuf};

const UNSUPPORTED: &str = "this needs Windows: Ferrosweep reads the Windows registry";

pub fn list_apps() -> Result<Vec<InstalledApp>> {
    bail!(UNSUPPORTED)
}

pub fn is_still_installed(_app: &InstalledApp) -> bool {
    false
}

pub fn is_elevated() -> bool {
    true
}

pub fn run(_cmd: &Command) -> Result<Option<i32>> {
    bail!(UNSUPPORTED)
}

pub fn file_scan_roots() -> Vec<ScanRoot> {
    Vec::new()
}

pub fn protected_paths() -> Vec<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .into_iter()
        .collect()
}

pub fn scan_registry(
    _app: &InstalledApp,
    _m: &AppMatcher,
    _install_dir: Option<&Path>,
) -> Vec<Leftover> {
    Vec::new()
}

pub fn export_registry(_key: &RegPath, _dest: &Path) -> Result<()> {
    bail!(UNSUPPORTED)
}

pub fn delete_registry_key(_key: &RegPath) -> Result<()> {
    bail!(UNSUPPORTED)
}

pub fn delete_registry_value(_key: &RegPath, _value: &str) -> Result<()> {
    bail!(UNSUPPORTED)
}

pub fn delete_service(_name: &str, _key: &RegPath) -> Result<()> {
    bail!(UNSUPPORTED)
}

pub fn export_registry_value(_key: &RegPath, _value: &str, _dest: &Path) -> Result<()> {
    bail!(UNSUPPORTED)
}

pub fn export_task(_path: &str, _dest: &Path) -> Result<()> {
    bail!(UNSUPPORTED)
}

pub fn delete_task(_path: &str) -> Result<()> {
    bail!(UNSUPPORTED)
}

pub fn import_task(_path: &str, _file: &Path) -> Result<()> {
    bail!(UNSUPPORTED)
}

pub fn firewall_rules_key() -> RegPath {
    RegPath::new(
        crate::model::Hive::LocalMachine,
        r"SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules",
    )
}

pub fn delete_firewall_rule(_id: &str) -> Result<()> {
    bail!(UNSUPPORTED)
}

pub fn import_registry(_file: &Path) -> Result<()> {
    bail!(UNSUPPORTED)
}

pub fn create_restore_point(_description: &str) -> Result<RestorePoint> {
    bail!("System Restore is a Windows feature")
}

pub fn pick_window_program(_timeout: std::time::Duration) -> Result<Option<PathBuf>> {
    bail!(UNSUPPORTED)
}

pub fn app_icon(_app: &InstalledApp, _size: u32) -> Option<crate::model::Icon> {
    None
}

pub fn untouchable_dirs() -> Vec<PathBuf> {
    Vec::new()
}

pub fn list_startup() -> Result<Vec<crate::startup::Entry>> {
    bail!(UNSUPPORTED)
}

pub fn set_startup_enabled(_entry: &crate::startup::Entry, _enabled: bool) -> Result<()> {
    bail!(UNSUPPORTED)
}
