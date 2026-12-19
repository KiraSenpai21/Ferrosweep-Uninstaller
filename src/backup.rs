//! Removal with a safety net: everything removed is first moved (files and
//! folders) or exported (registry) into a backup that `restore` can undo.

use crate::model::{Leftover, Target};
use crate::platform;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MANIFEST: &str = "manifest.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Entry {
    /// A file or folder, moved to `stored` (relative to the backup folder).
    Path { original: PathBuf, stored: PathBuf },
    /// A registry key or value, exported to `reg_file` (relative).
    Registry { target: Target, reg_file: PathBuf },
    /// A scheduled task, its definition saved to `xml_file` (relative).
    Task { path: String, xml_file: PathBuf },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub id: String,
    pub created_unix: u64,
    pub app_name: String,
    pub entries: Vec<Entry>,
    #[serde(default)]
    pub restored: bool,
}

/// Where backups are kept: `FERROSWEEP_BACKUP_DIR`, otherwise
/// `%LOCALAPPDATA%\Ferrosweep\backups` (or `~/.local/share/ferrosweep/backups`).
pub fn backup_root() -> PathBuf {
    if let Some(dir) = std::env::var_os("FERROSWEEP_BACKUP_DIR") {
        return PathBuf::from(dir);
    }
    // A folder chosen in Settings.
    if let Some(dir) = crate::settings::Settings::load().backup_dir {
        return dir;
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local).join("Ferrosweep").join("backups");
    }
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("ferrosweep").join("backups")
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn slug(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let s = s
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    s.chars().take(40).collect()
}

/// Move a file or folder, falling back to copy + delete across drives.
fn move_path(from: &Path, to: &Path) -> Result<()> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    copy_recursive(from, to).with_context(|| format!("copying {}", from.display()))?;
    if from.is_dir() {
        fs::remove_dir_all(from)
    } else {
        fs::remove_file(from)
    }
    .with_context(|| format!("removing {}", from.display()))
}

fn copy_recursive(from: &Path, to: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(from)?;
    if meta.is_dir() {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_recursive(&entry.path(), &to.join(entry.file_name()))?;
        }
    } else {
        fs::copy(from, to)?;
    }
    Ok(())
}

/// Outcome of removing a batch of leftovers.
#[derive(Debug, Default)]
pub struct Report {
    pub backup_id: Option<String>,
    pub removed: usize,
    pub failed: Vec<(String, String)>,
}

pub struct Session {
    dir: PathBuf,
    manifest: Manifest,
}

impl Session {
    pub fn create(app_name: &str) -> Result<Self> {
        let created = now_unix();
        let base = format!("{created}-{}", slug(app_name));
        let root = backup_root();
        let mut id = base.clone();
        let mut n = 1;
        while root.join(&id).exists() {
            n += 1;
            id = format!("{base}-{n}");
        }
        let dir = root.join(&id);
        fs::create_dir_all(&dir)
            .with_context(|| format!("creating backup folder {}", dir.display()))?;
        let manifest = Manifest {
            id,
            created_unix: created,
            app_name: app_name.into(),
            entries: vec![],
            restored: false,
        };
        let s = Self { dir, manifest };
        s.save()?;
        Ok(s)
    }

    fn save(&self) -> Result<()> {
        let json = serde_json::to_vec_pretty(&self.manifest)?;
        fs::write(self.dir.join(MANIFEST), json)?;
        Ok(())
    }

    fn remove_one(&mut self, l: &Leftover) -> Result<()> {
        let n = self.manifest.entries.len();
        match &l.target {
            Target::Path { path, .. } => {
                if !path.exists() {
                    return Ok(());
                }
                let name = path
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let stored = PathBuf::from("items").join(format!("{n:04}-{name}"));
                move_path(path, &self.dir.join(&stored))?;
                self.manifest.entries.push(Entry::Path {
                    original: path.clone(),
                    stored,
                });
            }
            Target::ScheduledTask { path } => {
                let xml_file = PathBuf::from(format!("{n:04}-task.xml"));
                platform::export_task(path, &self.dir.join(&xml_file))?;
                self.manifest.entries.push(Entry::Task {
                    path: path.clone(),
                    xml_file,
                });
                self.save()?;
                platform::delete_task(path)?;
            }
            Target::FirewallRule { id, .. } => {
                let reg_file = PathBuf::from(format!("{n:04}.reg"));
                let key = platform::firewall_rules_key();
                platform::export_registry_value(&key, id, &self.dir.join(&reg_file))?;
                self.manifest.entries.push(Entry::Registry {
                    target: l.target.clone(),
                    reg_file,
                });
                self.save()?;
                // A restored rule is back in the registry; the firewall loads
                // it at the next restart.
                platform::delete_firewall_rule(id)?;
            }
            Target::RegKey(key) | Target::RegValue { key, .. } | Target::Service { key, .. } => {
                let reg_file = PathBuf::from(format!("{n:04}.reg"));
                match &l.target {
                    // Only the one value, so restoring it leaves the key's other
                    // values (other programs' entries) alone.
                    Target::RegValue { value, .. } => {
                        platform::export_registry_value(key, value, &self.dir.join(&reg_file))?
                    }
                    _ => platform::export_registry(key, &self.dir.join(&reg_file))?,
                }
                self.manifest.entries.push(Entry::Registry {
                    target: l.target.clone(),
                    reg_file,
                });
                self.save()?;
                match &l.target {
                    Target::RegValue { key, value } => platform::delete_registry_value(key, value)?,
                    // Restoring a service brings its registration back; Windows
                    // picks it up at the next restart.
                    Target::Service { name, key } => platform::delete_service(name, key)?,
                    _ => platform::delete_registry_key(key)?,
                }
            }
        }
        self.save()
    }
}

/// Remove `items`, backing each one up first. Keeps going after failures.
pub fn remove(app_name: &str, items: &[Leftover]) -> Result<Report> {
    let mut session = Session::create(app_name)?;
    let mut report = Report {
        backup_id: Some(session.manifest.id.clone()),
        ..Default::default()
    };
    for l in items {
        match session.remove_one(l) {
            Ok(()) => report.removed += 1,
            Err(e) => report.failed.push((l.target.to_string(), format!("{e:#}"))),
        }
    }
    if session.manifest.entries.is_empty() {
        let _ = fs::remove_dir_all(&session.dir);
        report.backup_id = None;
    }
    Ok(report)
}

fn load(dir: &Path) -> Result<Manifest> {
    let data = fs::read(dir.join(MANIFEST))
        .with_context(|| format!("reading backup in {}", dir.display()))?;
    Ok(serde_json::from_slice(&data)?)
}

/// All backups, newest first.
pub fn list() -> Result<Vec<Manifest>> {
    let root = backup_root();
    let Ok(entries) = fs::read_dir(&root) else {
        return Ok(vec![]);
    };
    let mut out: Vec<Manifest> = entries
        .flatten()
        .filter_map(|e| load(&e.path()).ok())
        .collect();
    out.sort_by(|a, b| b.created_unix.cmp(&a.created_unix).then(b.id.cmp(&a.id)));
    Ok(out)
}

/// Put everything in a backup back where it was. Returns per-item errors.
pub fn restore(id: &str) -> Result<Vec<String>> {
    let dir = backup_root().join(id);
    let mut manifest = load(&dir).with_context(|| format!("no backup named {id:?}"))?;
    if manifest.restored {
        bail!("backup {id} was already restored");
    }
    let mut errors = Vec::new();
    for entry in manifest.entries.iter().rev() {
        let res = match entry {
            Entry::Path { original, stored } => {
                if original.exists() {
                    Err(anyhow::anyhow!(
                        "{} already exists; left the backup copy in place",
                        original.display()
                    ))
                } else {
                    move_path(&dir.join(stored), original)
                }
            }
            Entry::Registry { reg_file, .. } => platform::import_registry(&dir.join(reg_file)),
            Entry::Task { path, xml_file } => platform::import_task(path, &dir.join(xml_file)),
        };
        if let Err(e) = res {
            errors.push(format!("{e:#}"));
        }
    }
    manifest.restored = true;
    fs::write(dir.join(MANIFEST), serde_json::to_vec_pretty(&manifest)?)?;
    Ok(errors)
}

/// Delete a backup for good.
pub fn delete(id: &str) -> Result<()> {
    let dir = backup_root().join(id);
    load(&dir).with_context(|| format!("no backup named {id:?}"))?;
    fs::remove_dir_all(&dir)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Confidence;

    #[test]
    fn remove_and_restore_files() {
        let base =
            std::env::temp_dir().join(format!("ferrosweep-backup-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        // Tests in this module share the env var, so keep them in one test.
        std::env::set_var("FERROSWEEP_BACKUP_DIR", base.join("backups"));

        let victim = base.join("data/Widgetron");
        fs::create_dir_all(victim.join("sub")).unwrap();
        fs::write(victim.join("sub/a.txt"), b"hello").unwrap();
        let file = base.join("data/Widgetron.lnk");
        fs::write(&file, b"lnk").unwrap();

        let items = vec![
            Leftover {
                target: Target::Path {
                    path: victim.clone(),
                    is_dir: true,
                },
                confidence: Confidence::High,
                reason: String::new(),
                size: None,
                owner: None,
            },
            Leftover {
                target: Target::Path {
                    path: file.clone(),
                    is_dir: false,
                },
                confidence: Confidence::High,
                reason: String::new(),
                size: None,
                owner: None,
            },
        ];
        let report = remove("Widgetron 1.0", &items).unwrap();
        assert_eq!(report.removed, 2);
        assert!(report.failed.is_empty());
        assert!(!victim.exists() && !file.exists());

        let backups = list().unwrap();
        assert_eq!(backups.len(), 1);
        assert_eq!(backups[0].entries.len(), 2);
        let id = report.backup_id.unwrap();
        assert!(id.ends_with("widgetron-1-0"));

        let errors = restore(&id).unwrap();
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(fs::read(victim.join("sub/a.txt")).unwrap(), b"hello");
        assert!(file.exists());
        assert!(restore(&id).is_err(), "double restore is refused");

        delete(&id).unwrap();
        assert!(list().unwrap().is_empty());
        let _ = fs::remove_dir_all(&base);
    }
}
