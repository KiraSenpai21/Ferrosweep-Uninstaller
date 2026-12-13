//! Finding files and folders an app left behind. Registry scanning lives in
//! the platform module; this part is platform independent.

use crate::cmdline;
use crate::matcher::{AppMatcher, MatchStrength};
use crate::model::{Confidence, InstalledApp, Leftover, Target};
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

/// A folder whose children are checked for leftovers, such as `%APPDATA%`.
#[derive(Debug, Clone)]
pub struct ScanRoot {
    pub path: PathBuf,
    /// Upper bound for the confidence of anything found here (for roots
    /// that hold user documents, for example).
    pub cap: Confidence,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl ScanRoot {
    #[cfg(test)]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            cap: Confidence::High,
        }
    }

    pub fn capped(path: impl Into<PathBuf>, cap: Confidence) -> Self {
        Self {
            path: path.into(),
            cap,
        }
    }
}

fn strength_confidence(s: MatchStrength) -> Option<Confidence> {
    match s {
        MatchStrength::Exact | MatchStrength::Strong => Some(Confidence::High),
        MatchStrength::Token => Some(Confidence::Low),
        MatchStrength::Publisher => None,
    }
}

/// Name used for matching: folder name, or file name without the
/// extension for shortcuts.
fn candidate_name(path: &Path, is_dir: bool) -> Option<String> {
    if is_dir {
        return path.file_name().map(|n| n.to_string_lossy().into_owned());
    }
    let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
    if matches!(ext.as_str(), "lnk" | "url") {
        path.file_stem().map(|n| n.to_string_lossy().into_owned())
    } else {
        None
    }
}

fn path_eq(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_lowercase()
    };
    norm(a) == norm(b)
}

/// True if `path` is `base` or inside it (case-insensitive, as on Windows).
pub fn path_within(path: &Path, base: &Path) -> bool {
    let p = path.to_string_lossy().replace('/', "\\").to_lowercase();
    let b = base
        .to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase();
    p == b || p.starts_with(&format!("{b}\\"))
}

/// True if a registry value (a command line, a path) refers to a file inside
/// `dir`. Environment variables are expanded first.
pub fn refers_to(data: &str, dir: &Path) -> bool {
    let dir = dir.to_string_lossy().replace('/', "\\");
    let dir = dir.trim_end_matches('\\').to_lowercase();
    // Never treat a drive root ("c:") as an install folder.
    dir.len() > 3
        && cmdline::expand_env(data)
            .to_lowercase()
            .contains(&format!("{dir}\\"))
}

/// Refuse paths that must never be removed as a whole: drive roots, scan
/// roots and anything that contains a scan root.
pub fn is_protected(path: &Path, protected: &[PathBuf]) -> bool {
    let s = path.to_string_lossy();
    let trimmed = s.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() || trimmed.ends_with(':') || path.parent().is_none() {
        return true;
    }
    protected.iter().any(|p| path_within(p, path))
}

/// Total size in bytes of a file or folder.
pub fn size_of(path: &Path) -> u64 {
    WalkDir::new(path)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

fn path_leftover(path: PathBuf, is_dir: bool, confidence: Confidence, reason: String) -> Leftover {
    Leftover {
        target: Target::Path { path, is_dir },
        confidence,
        reason,
        size: None,
        owner: None,
    }
}

/// Scan one root.
fn scan_root(m: &AppMatcher, root: &ScanRoot, protected: &[PathBuf]) -> Vec<Leftover> {
    let Ok(entries) = fs::read_dir(&root.path) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let is_dir = ft.is_dir();
        let Some(name) = candidate_name(&path, is_dir) else {
            continue;
        };
        let Some(strength) = m.classify(&name) else {
            continue;
        };
        if is_protected(&path, protected) {
            continue;
        }
        if strength == MatchStrength::Publisher {
            if is_dir {
                found.extend(scan_publisher_dir(m, &path, root.cap, protected));
            }
            continue;
        }
        if let Some(conf) = strength_confidence(strength) {
            let reason = format!("name matches the app ({strength:?})").to_lowercase();
            found.push(path_leftover(path, is_dir, conf.min(root.cap), reason));
        }
    }
    found
}

/// Inside a publisher folder, flag the children that belong to the app. If
/// nothing else is in there, flag the publisher folder itself instead.
fn scan_publisher_dir(
    m: &AppMatcher,
    dir: &Path,
    cap: Confidence,
    protected: &[PathBuf],
) -> Vec<Leftover> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut matched = Vec::new();
    let mut others = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let name = if is_dir {
            path.file_name().map(|n| n.to_string_lossy().into_owned())
        } else {
            path.file_stem().map(|n| n.to_string_lossy().into_owned())
        };
        match name {
            Some(n) if m.is_app_name(&n) && !is_protected(&path, protected) => {
                matched.push((path, is_dir))
            }
            _ => others += 1,
        }
    }
    if others == 0 && !is_protected(dir, protected) {
        let reason = if matched.is_empty() {
            "empty folder of the app's publisher".to_string()
        } else {
            "publisher folder that only holds this app's data".to_string()
        };
        return vec![path_leftover(
            dir.to_path_buf(),
            true,
            Confidence::Medium.min(cap),
            reason,
        )];
    }
    matched
        .into_iter()
        .map(|(p, d)| {
            path_leftover(
                p,
                d,
                Confidence::High.min(cap),
                "app folder inside the publisher's folder".into(),
            )
        })
        .collect()
}

/// The app's install folder: `InstallLocation` if registered, otherwise
/// the folder of its icon or uninstaller, but only when that folder's name
/// matches the app.
pub fn install_dir(app: &InstalledApp, m: &AppMatcher) -> Option<PathBuf> {
    if let Some(dir) = &app.install_location {
        return Some(dir.clone());
    }
    let from_icon = app.display_icon.as_deref().map(|icon| {
        let icon = icon.trim().trim_matches('"');
        // Drop a trailing ",<index>".
        let icon = match icon.rsplit_once(',') {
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
        };
        cmdline::expand_env(icon.trim_matches('"'))
    });
    let from_uninstaller = app
        .uninstall_string
        .as_deref()
        .and_then(cmdline::parse)
        .map(|c| cmdline::expand_env(&c.program));
    [from_icon, from_uninstaller]
        .into_iter()
        .flatten()
        .find_map(|file| {
            // Work on the string so Windows paths are handled on any host.
            // Uninstallers often sit in a subfolder ("uninst", "bin"): try two levels.
            let mut cur = file.as_str();
            for _ in 0..2 {
                cur = &cur[..cur.rfind(['\\', '/'])?];
                let name = &cur[cur.rfind(['\\', '/']).map_or(0, |j| j + 1)..];
                if m.is_app_name(name) {
                    return Some(PathBuf::from(cur));
                }
            }
            None
        })
}

/// Scan all roots in parallel and add the install folder if it still exists.
/// Nothing at or above a root or an `extra_protected` folder is flagged.
pub fn scan_files(
    m: &AppMatcher,
    install_dir: Option<&Path>,
    roots: &[ScanRoot],
    extra_protected: &[PathBuf],
) -> Vec<Leftover> {
    let protected: Vec<PathBuf> = roots
        .iter()
        .map(|r| r.path.clone())
        .chain(extra_protected.iter().cloned())
        .collect();
    let mut found: Vec<Leftover> = std::thread::scope(|s| {
        let handles: Vec<_> = roots
            .iter()
            .map(|r| s.spawn(|| scan_root(m, r, &protected)))
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    });

    if let Some(dir) = install_dir {
        if dir.is_dir() && !is_protected(dir, &protected) {
            found.push(path_leftover(
                dir.to_path_buf(),
                true,
                Confidence::High,
                "install location".into(),
            ));
        }
    }
    found
}

/// Remove duplicates and anything inside an already-listed folder or key.
pub fn dedupe(mut items: Vec<Leftover>) -> Vec<Leftover> {
    // Shorter paths first, so parents are seen before their children.
    items.sort_by_key(|l| (l.target.to_string().len(), std::cmp::Reverse(l.confidence)));
    let mut out: Vec<Leftover> = Vec::new();
    'next: for item in items {
        for kept in &mut out {
            let covered = match (&kept.target, &item.target) {
                (
                    Target::Path {
                        path: a,
                        is_dir: true,
                    },
                    Target::Path { path: b, .. },
                ) => path_within(b, a),
                (Target::Path { path: a, .. }, Target::Path { path: b, .. }) => path_eq(a, b),
                (Target::RegKey(a), Target::RegKey(b)) => b.is_within(a),
                (Target::RegKey(a), Target::RegValue { key, .. }) => key.is_within(a),
                (a @ Target::RegValue { .. }, b @ Target::RegValue { .. }) => a == b,
                _ => false,
            };
            if covered {
                // A child found with more certainty raises the parent's confidence
                // only when they are the same item.
                if kept.target == item.target && item.confidence > kept.confidence {
                    kept.confidence = item.confidence;
                }
                continue 'next;
            }
        }
        out.push(item);
    }
    out
}

/// Fill in sizes, then sort for display: most certain first.
pub fn finalize(mut items: Vec<Leftover>) -> Vec<Leftover> {
    for l in &mut items {
        if let Target::Path { path, .. } = &l.target {
            l.size = Some(size_of(path));
        }
    }
    items.sort_by(|a, b| {
        b.confidence
            .cmp(&a.confidence)
            .then_with(|| a.target.kind_label().cmp(b.target.kind_label()))
            .then_with(|| {
                a.target
                    .to_string()
                    .to_lowercase()
                    .cmp(&b.target.to_string().to_lowercase())
            })
    });
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let p =
                std::env::temp_dir().join(format!("ferrosweep-test-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn touch(p: &Path) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b"x").unwrap();
    }

    fn paths(items: &[Leftover]) -> Vec<String> {
        let mut v: Vec<String> = items
            .iter()
            .map(|l| match &l.target {
                Target::Path { path, .. } => {
                    path.file_name().unwrap().to_string_lossy().into_owned()
                }
                other => other.to_string(),
            })
            .collect();
        v.sort();
        v
    }

    #[test]
    fn finds_app_folders_and_shortcuts() {
        let t = TempDir::new("scan");
        let appdata = t.0.join("AppData");
        let desktop = t.0.join("Desktop");
        touch(&appdata.join("Widgetron/settings.ini"));
        touch(&appdata.join("OtherApp/settings.ini"));
        touch(&desktop.join("Widgetron.lnk"));
        touch(&desktop.join("Widgetron.txt"));
        touch(&desktop.join("Other.lnk"));

        let app = InstalledApp::manual("Widgetron 2.1 (x64)", Some("Acme Corp"), None);
        let m = AppMatcher::new(&app);
        let found = scan_files(
            &m,
            None,
            &[ScanRoot::new(&appdata), ScanRoot::new(&desktop)],
            &[],
        );
        assert_eq!(paths(&found), ["Widgetron", "Widgetron.lnk"]);
        assert!(found.iter().all(|l| l.confidence == Confidence::High));
    }

    #[test]
    fn publisher_folder_handling() {
        let t = TempDir::new("pub");
        let root = t.0.join("Roaming");
        // Shared publisher folder: only the app's subfolder is flagged.
        touch(&root.join("Acme/Widgetron/a.dat"));
        touch(&root.join("Acme/Gizmo/b.dat"));
        let app = InstalledApp::manual("Widgetron", Some("Acme Inc."), None);
        let m = AppMatcher::new(&app);
        let found = scan_files(&m, None, &[ScanRoot::new(&root)], &[]);
        assert_eq!(paths(&found), ["Widgetron"]);

        // Publisher folder holding only this app: flag the whole folder.
        fs::remove_dir_all(root.join("Acme/Gizmo")).unwrap();
        let found = scan_files(&m, None, &[ScanRoot::new(&root)], &[]);
        assert_eq!(paths(&found), ["Acme"]);
        assert_eq!(found[0].confidence, Confidence::Medium);
    }

    #[test]
    fn install_dir_and_caps_and_protection() {
        let t = TempDir::new("inst");
        let pf = t.0.join("Program Files");
        let docs = t.0.join("Documents");
        touch(&pf.join("Widgetron/w.exe"));
        touch(&docs.join("Widgetron/save.dat"));
        let app = InstalledApp::manual("Widgetron", None, Some(pf.join("Widgetron")));
        let m = AppMatcher::new(&app);
        let roots = [ScanRoot::new(&pf), ScanRoot::capped(&docs, Confidence::Low)];
        let found = dedupe(scan_files(&m, app.install_location.as_deref(), &roots, &[]));
        assert_eq!(found.len(), 2, "{found:#?}");
        let doc = found
            .iter()
            .find(|l| matches!(&l.target, Target::Path { path, .. } if path.starts_with(&docs)))
            .unwrap();
        assert_eq!(doc.confidence, Confidence::Low);

        // An install location pointing at a scan root is never flagged.
        let bad = InstalledApp::manual("Widgetron", None, Some(pf.clone()));
        let found = scan_files(&m, bad.install_location.as_deref(), &roots, &[]);
        assert!(found
            .iter()
            .all(|l| !matches!(&l.target, Target::Path { path, .. } if path_eq(path, &pf))));
    }

    #[test]
    fn guesses_install_dir_from_icon_or_uninstaller() {
        let mut app = InstalledApp::manual("Widgetron", Some("Acme"), None);
        app.display_icon = Some(r#""C:\Program Files\Widgetron\w.exe",0"#.into());
        let m = AppMatcher::new(&app);
        let dir = install_dir(&app, &m).unwrap();
        assert!(dir.to_string_lossy().ends_with("Widgetron"), "{dir:?}");

        app.display_icon = None;
        app.uninstall_string = Some(r"C:\Program Files\Widgetron\uninst\u.exe /S".into());
        let dir = install_dir(&app, &m).unwrap();
        assert!(dir.to_string_lossy().ends_with("Widgetron"), "{dir:?}");

        // A shared folder is never guessed.
        app.uninstall_string = Some(r"C:\Windows\System32\msiexec.exe /X{x}".into());
        assert!(install_dir(&app, &m).is_none());
    }

    #[test]
    fn refers_to_install_folder() {
        let dir = Path::new(r"C:\Program Files\Widgetron");
        assert!(refers_to(r#""C:\Program Files\Widgetron\w.exe" "%1""#, dir));
        assert!(refers_to(r"c:\program files\widgetron\bin\x.dll", dir));
        assert!(!refers_to(r"C:\Program Files\Widgetron2\w.exe", dir));
        assert!(!refers_to(r"C:\Windows\notepad.exe", dir));
        assert!(!refers_to(r"C:\anything", Path::new(r"C:\")));
    }

    #[test]
    fn protection_rules() {
        let roots = vec![PathBuf::from(r"C:\Users\me\AppData\Roaming")];
        assert!(is_protected(Path::new(r"C:\"), &roots));
        assert!(is_protected(Path::new(r"C:\Users\me"), &roots));
        assert!(is_protected(
            Path::new(r"C:\Users\me\AppData\Roaming"),
            &roots
        ));
        assert!(!is_protected(
            Path::new(r"C:\Users\me\AppData\Roaming\Foo"),
            &roots
        ));
        assert!(is_protected(Path::new("/"), &roots));
    }

    #[test]
    fn dedupe_drops_children() {
        let mk =
            |p: &str, d: bool| path_leftover(PathBuf::from(p), d, Confidence::High, String::new());
        let out = dedupe(vec![
            mk(r"C:\A\B\c.txt", false),
            mk(r"C:\A\B", true),
            mk(r"C:\A\B", true),
            mk(r"C:\A\BC", true),
        ]);
        assert_eq!(out.len(), 2);
    }
}
