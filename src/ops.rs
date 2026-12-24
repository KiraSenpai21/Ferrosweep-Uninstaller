//! High-level operations used by both front ends.

use crate::matcher::AppMatcher;
use crate::model::{Confidence, Target};
use crate::model::{InstalledApp, Leftover, ScanLevel};
use crate::{leftovers, platform, store};
use anyhow::Result;
use std::path::Path;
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

fn raw_leftovers(app: &InstalledApp) -> Vec<Leftover> {
    let m = AppMatcher::new(app);
    let dir = leftovers::install_dir(app, &m);
    let roots = platform::file_scan_roots();
    let mut found = leftovers::scan_files(&m, dir.as_deref(), &roots, &platform::protected_paths());
    found.extend(platform::scan_registry(app, &m, dir.as_deref()));
    // A Store app's data folder, which Windows can leave behind.
    if let (Some(pkg), Some(local)) = (&app.store, std::env::var_os("LOCALAPPDATA")) {
        let data = store::data_dir(pkg, std::path::Path::new(&local));
        if data.is_dir() {
            found.push(Leftover {
                target: Target::Path {
                    path: data,
                    is_dir: true,
                },
                confidence: Confidence::High,
                reason: "the Store app's data folder".into(),
                size: None,
                owner: None,
            });
        }
    }
    // Folders Windows manages itself (such as WindowsApps) are off limits,
    // including everything inside them.
    let untouchable = platform::untouchable_dirs();
    found.retain(|l| match &l.target {
        Target::Path { path, .. } => !untouchable.iter().any(|u| leftovers::path_within(path, u)),
        _ => true,
    });
    found
}

/// Everything the app left behind, at or above the scan level's confidence.
pub fn find_leftovers(app: &InstalledApp, level: ScanLevel) -> Vec<Leftover> {
    find_leftovers_many(std::slice::from_ref(app), level)
}

/// Leftovers of several programs at once. When there is more than one
/// program, each item records which program it belongs to.
pub fn find_leftovers_many(apps: &[InstalledApp], level: ScanLevel) -> Vec<Leftover> {
    let min = level.min_confidence();
    let mut found = Vec::new();
    for app in apps {
        for mut l in raw_leftovers(app) {
            if l.confidence >= min {
                if apps.len() > 1 {
                    l.owner = Some(app.name.clone());
                }
                found.push(l);
            }
        }
    }
    leftovers::finalize(leftovers::dedupe(found))
}

/// Folder names that are too general to tie a program file to one program.
const SHARED_FOLDERS: &[&str] = &[
    "program files",
    "program files (x86)",
    "windows",
    "system32",
    "syswow64",
    "appdata",
    "local",
    "roaming",
    "locallow",
    "programs",
    "users",
    "programdata",
    "common files",
    "bin",
];

fn path_parts(path: &str) -> Vec<&str> {
    path.split(['\\', '/']).filter(|p| !p.is_empty()).collect()
}

/// Find the installed program that a running program file belongs to (for
/// picking a program by clicking one of its windows). Returns its index.
///
/// First by install folder (the most specific one wins), then by the names
/// of the folders the file sits in, then by the file's own name.
pub fn find_app_for_exe(apps: &[InstalledApp], exe: &Path) -> Option<usize> {
    let exe_str = exe.to_string_lossy();
    let mut best: Option<(usize, usize)> = None;
    for (i, app) in apps.iter().enumerate() {
        let m = AppMatcher::new(app);
        let Some(dir) = leftovers::install_dir(app, &m) else {
            continue;
        };
        let dir_str = dir.to_string_lossy();
        let parts = path_parts(&dir_str);
        let too_general = parts.len() < 2
            || parts
                .last()
                .is_some_and(|l| SHARED_FOLDERS.contains(&l.to_lowercase().as_str()));
        if too_general || !leftovers::path_within(exe, &dir) {
            continue;
        }
        if best.is_none_or(|(_, len)| dir_str.len() > len) {
            best = Some((i, dir_str.len()));
        }
    }
    if let Some((i, _)) = best {
        return Some(i);
    }

    let parts = path_parts(&exe_str);
    let file = parts.last().copied().unwrap_or_default();
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let folders = parts.iter().rev().skip(1).take(3).copied();
    for name in folders.chain(std::iter::once(stem)) {
        if SHARED_FOLDERS.contains(&name.to_lowercase().as_str()) {
            continue;
        }
        let matches: Vec<usize> = (0..apps.len())
            .filter(|&i| AppMatcher::new(&apps[i]).is_app_name(name))
            .collect();
        // Prefer a single visible program over hidden components.
        let visible: Vec<usize> = matches
            .iter()
            .copied()
            .filter(|&i| !apps[i].is_system)
            .collect();
        match (visible.as_slice(), matches.as_slice()) {
            ([one], _) | ([], [one]) => return Some(*one),
            _ => {}
        }
    }
    None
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

/// The program list as CSV (for a spreadsheet): name, version, publisher,
/// size in MB, install date, type and install folder.
pub fn programs_csv(apps: &[InstalledApp]) -> String {
    fn field(s: &str) -> String {
        if s.contains([',', '"', '\n', '\r']) {
            format!("\"{}\"", s.replace('"', "\"\""))
        } else {
            s.to_string()
        }
    }
    let mut out = String::from("Name,Version,Publisher,Size (MB),Installed,Type,Folder\r\n");
    for a in apps {
        let kind = if a.store.is_some() {
            "Store app"
        } else if a.is_system {
            "System component"
        } else {
            "Program"
        };
        let size = a
            .estimated_size_kb
            .map(|k| format!("{:.1}", k as f64 / 1024.0))
            .unwrap_or_default();
        let folder = a
            .install_location
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let row = [
            a.name.as_str(),
            a.version.as_deref().unwrap_or(""),
            a.publisher.as_deref().unwrap_or(""),
            &size,
            a.install_date.as_deref().unwrap_or(""),
            kind,
            &folder,
        ];
        out.push_str(&row.iter().map(|f| field(f)).collect::<Vec<_>>().join(","));
        out.push_str("\r\n");
    }
    out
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

    fn app(name: &str, publisher: &str, dir: Option<&str>) -> InstalledApp {
        InstalledApp::manual(name, Some(publisher), dir.map(std::path::PathBuf::from))
    }

    #[test]
    fn exe_to_app() {
        let apps = vec![
            app(
                "Widgetron 2.1 (x64)",
                "Acme Inc.",
                Some(r"C:\Program Files\Widgetron"),
            ),
            app(
                "Widgetron Helper",
                "Acme Inc.",
                Some(r"C:\Program Files\Widgetron\helper"),
            ),
            app("Bad Entry", "Nobody", Some(r"C:\Program Files")),
            app("Quillpad Notes", "Quill Software", None),
        ];
        let find = |p: &str| find_app_for_exe(&apps, Path::new(p));
        assert_eq!(find(r"C:\Program Files\Widgetron\bin\w.exe"), Some(0));
        // The most specific install folder wins.
        assert_eq!(find(r"C:\Program Files\Widgetron\helper\h.exe"), Some(1));
        // No install folder: matched by folder name, then by file name.
        assert_eq!(
            find(r"C:\Users\me\AppData\Local\Quillpad\app\run.exe"),
            Some(3)
        );
        assert_eq!(find(r"D:\Tools\quillpad.exe"), Some(3));
        // A too-general install folder ("C:\Program Files") never claims files.
        assert_eq!(find(r"C:\Program Files\Other\o.exe"), None);
        assert_eq!(find(r"C:\Windows\explorer.exe"), None);
    }

    #[test]
    fn csv_export_quotes_awkward_fields() {
        let mut a = app(
            "Widgetron, Deluxe",
            "Acme \"Inc\"",
            Some(r"C:\Program Files\W"),
        );
        a.estimated_size_kb = Some(2048);
        let csv = programs_csv(&[a]);
        let mut lines = csv.lines();
        assert_eq!(
            lines.next(),
            Some("Name,Version,Publisher,Size (MB),Installed,Type,Folder")
        );
        assert_eq!(
            lines.next(),
            Some(r#""Widgetron, Deluxe",,"Acme ""Inc""",2.0,,Program,C:\Program Files\W"#)
        );
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(5 * 1024 * 1024), "5.0 MB");
    }
}
