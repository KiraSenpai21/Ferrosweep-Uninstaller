//! High-level operations used by both front ends.

use crate::matcher::AppMatcher;
use crate::model::{InstalledApp, Leftover, ScanLevel};
use crate::{leftovers, platform};
use anyhow::Result;
use std::time::{Duration, Instant};

/// Installed programs sorted by name. System components and updates are
/// left out unless `all` is set.
pub fn installed_apps(all: bool) -> Result<Vec<InstalledApp>> {
    let mut apps = platform::list_apps()?;
    if !all {
        apps.retain(|a| !a.is_system);
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps.dedup_by(|a, b| {
        a.name == b.name && a.version == b.version && a.registry_key == b.registry_key
    });
    Ok(apps)
}

/// Everything the app left behind, at or above the scan level's confidence.
pub fn find_leftovers(app: &InstalledApp, level: ScanLevel) -> Vec<Leftover> {
    let m = AppMatcher::new(app);
    let dir = leftovers::install_dir(app, &m);
    let roots = platform::file_scan_roots();
    let mut found = leftovers::scan_files(&m, dir.as_deref(), &roots, &platform::protected_paths());
    found.extend(platform::scan_registry(app, &m, dir.as_deref()));
    let min = level.min_confidence();
    found.retain(|l| l.confidence >= min);
    leftovers::finalize(leftovers::dedupe(found))
}

/// Many uninstallers start a copy of themselves and exit right away, so
/// wait up to `timeout` for the program's entry to disappear.
/// Returns true once the program is gone.
pub fn wait_until_gone(app: &InstalledApp, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !platform::is_still_installed(app) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    !platform::is_still_installed(app)
}

/// "1.5 MB" style sizes.
pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(5 * 1024 * 1024), "5.0 MB");
    }
}
