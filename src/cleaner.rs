//! Quick cleaner: caches, temporary files and other junk that Windows and
//! programs recreate as needed. Files are deleted for good (that is what
//! frees the space); files in use are skipped.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use walkdir::WalkDir;

/// Temporary files younger than this may still be in use, so they stay.
const TEMP_MIN_AGE: Duration = Duration::from_secs(24 * 3600);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// Everything inside a folder (the folder itself stays), optionally
    /// only files not changed for a while.
    Contents {
        dir: PathBuf,
        min_age: Option<Duration>,
    },
    /// Files in a folder whose names start and end a certain way.
    Matching {
        dir: PathBuf,
        prefix: String,
        suffix: String,
    },
    File(PathBuf),
    RecycleBin,
}

#[derive(Debug, Clone)]
pub struct Category {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    /// Ticked unless the user changes it.
    pub default_on: bool,
    /// Some places need administrator rights to clean fully.
    pub needs_admin: bool,
    pub places: Vec<Place>,
}

/// What a scan found in one category.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    pub id: String,
    pub name: String,
    pub description: String,
    pub default_on: bool,
    pub needs_admin: bool,
    pub bytes: u64,
    pub files: u64,
}

/// What cleaning did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cleaned {
    pub bytes: u64,
    pub files: u64,
    /// Files in use or protected, left alone.
    pub skipped: u64,
}

fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn contents(dir: PathBuf) -> Place {
    Place::Contents { dir, min_age: None }
}

/// Browser cache folders in every profile of the installed browsers.
fn browser_caches(local: &Path) -> Vec<Place> {
    let mut out = Vec::new();
    let chromium = [
        r"Google\Chrome\User Data",
        r"Microsoft\Edge\User Data",
        r"BraveSoftware\Brave-Browser\User Data",
        r"Vivaldi\User Data",
    ];
    for base in chromium {
        let Ok(profiles) = fs::read_dir(local.join(base)) else {
            continue;
        };
        for p in profiles.flatten().filter(|p| p.path().is_dir()) {
            for cache in ["Cache", "Code Cache", "GPUCache"] {
                let dir = p.path().join(cache);
                if dir.is_dir() {
                    out.push(contents(dir));
                }
            }
        }
    }
    if let Ok(profiles) = fs::read_dir(local.join(r"Mozilla\Firefox\Profiles")) {
        for p in profiles.flatten() {
            let dir = p.path().join("cache2");
            if dir.is_dir() {
                out.push(contents(dir));
            }
        }
    }
    out
}

/// The categories, with places resolved for this machine and user.
pub fn categories() -> Vec<Category> {
    let local = env_dir("LOCALAPPDATA");
    let windows = env_dir("SystemRoot");
    let program_data = env_dir("ProgramData");
    let l = |p: &str| local.as_ref().map(|d| d.join(p));
    let w = |p: &str| windows.as_ref().map(|d| d.join(p));
    let d = |p: &str| program_data.as_ref().map(|d| d.join(p));
    let aged = |dir: Option<PathBuf>| {
        dir.map(|dir| Place::Contents {
            dir,
            min_age: Some(TEMP_MIN_AGE),
        })
    };
    let all =
        |dirs: Vec<Option<PathBuf>>| dirs.into_iter().flatten().map(contents).collect::<Vec<_>>();

    let mut thumbnails = Vec::new();
    if let Some(dir) = l(r"Microsoft\Windows\Explorer") {
        for prefix in ["thumbcache_", "iconcache_"] {
            thumbnails.push(Place::Matching {
                dir: dir.clone(),
                prefix: prefix.into(),
                suffix: ".db".into(),
            });
        }
    }
    let mut crash = all(vec![
        l("CrashDumps"),
        d(r"Microsoft\Windows\WER\ReportArchive"),
        d(r"Microsoft\Windows\WER\ReportQueue"),
        w("Minidump"),
    ]);
    crash.extend(w("MEMORY.DMP").map(Place::File));

    vec![
        Category {
            id: "user-temp",
            name: "Your temporary files",
            description: "Files programs left in your Temp folder. Only files untouched for a day are removed.",
            default_on: true,
            needs_admin: false,
            places: aged(Some(std::env::temp_dir())).into_iter().collect(),
        },
        Category {
            id: "windows-temp",
            name: "Windows temporary files",
            description: "Windows' own Temp folder. Only files untouched for a day are removed.",
            default_on: true,
            needs_admin: true,
            places: aged(w("Temp")).into_iter().collect(),
        },
        Category {
            id: "crash",
            name: "Crash dumps and error reports",
            description: "Memory dumps and reports saved when programs or Windows crashed.",
            default_on: true,
            needs_admin: true,
            places: crash,
        },
        Category {
            id: "thumbnails",
            name: "Thumbnail and icon cache",
            description: "Picture previews and icons Explorer saved. Rebuilt as you browse folders.",
            default_on: true,
            needs_admin: false,
            places: thumbnails,
        },
        Category {
            id: "shaders",
            name: "Graphics shader cache",
            description: "Compiled shaders saved by DirectX and the graphics driver. Rebuilt when games and apps start.",
            default_on: true,
            needs_admin: false,
            places: all(vec![l("D3DSCache"), l(r"NVIDIA\DXCache"), l(r"NVIDIA\GLCache"), l(r"AMD\DxCache")]),
        },
        Category {
            id: "windows-update",
            name: "Windows Update downloads",
            description: "Update files Windows downloaded. Installed updates no longer need them; Windows downloads again if it does.",
            default_on: false,
            needs_admin: true,
            places: aged(w(r"SoftwareDistribution\Download")).into_iter().collect(),
        },
        Category {
            id: "delivery-optimization",
            name: "Delivery Optimization cache",
            description: "Update pieces Windows keeps to share with other PCs.",
            default_on: false,
            needs_admin: true,
            places: all(vec![w(r"ServiceProfiles\NetworkService\AppData\Local\Microsoft\Windows\DeliveryOptimization\Cache")]),
        },
        Category {
            id: "browsers",
            name: "Browser caches",
            description: "Web pages and images browsers saved (Chrome, Edge, Brave, Vivaldi, Firefox). Sites may load slower once. Close the browsers first.",
            default_on: false,
            needs_admin: false,
            places: local.as_deref().map(browser_caches).unwrap_or_default(),
        },
        Category {
            id: "recycle-bin",
            name: "Recycle Bin",
            description: "Files you deleted. Once emptied they cannot be brought back.",
            default_on: false,
            needs_admin: false,
            places: vec![Place::RecycleBin],
        },
    ]
}

fn old_enough(meta: &fs::Metadata, min_age: Option<Duration>) -> bool {
    let Some(age) = min_age else { return true };
    let changed = meta.modified().unwrap_or(SystemTime::now());
    SystemTime::now()
        .duration_since(changed)
        .is_ok_and(|d| d >= age)
}

/// The files a place would remove, with their sizes.
fn files_of(place: &Place) -> Vec<(PathBuf, u64)> {
    match place {
        Place::Contents { dir, min_age } => WalkDir::new(dir)
            .min_depth(1)
            .follow_links(false)
            .into_iter()
            .flatten()
            .filter(|e| e.file_type().is_file())
            .filter_map(|e| {
                let meta = e.metadata().ok()?;
                old_enough(&meta, *min_age).then(|| (e.into_path(), meta.len()))
            })
            .collect(),
        Place::Matching {
            dir,
            prefix,
            suffix,
        } => fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_lowercase();
                let meta = e.metadata().ok()?;
                (meta.is_file()
                    && name.starts_with(prefix.as_str())
                    && name.ends_with(suffix.as_str()))
                .then(|| (e.path(), meta.len()))
            })
            .collect(),
        Place::File(path) => fs::metadata(path)
            .ok()
            .filter(|m| m.is_file())
            .map(|m| vec![(path.clone(), m.len())])
            .unwrap_or_default(),
        Place::RecycleBin => Vec::new(),
    }
}

#[cfg(any(
    windows,
    all(
        unix,
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android")
    )
))]
mod bin {
    use trash::os_limited;

    pub fn measure() -> (u64, u64) {
        let Ok(items) = os_limited::list() else {
            return (0, 0);
        };
        let bytes = items
            .iter()
            .filter_map(|i| os_limited::metadata(i).ok())
            .map(|m| match m.size {
                trash::TrashItemSize::Bytes(b) => b,
                trash::TrashItemSize::Entries(_) => 0,
            })
            .sum();
        (bytes, items.len() as u64)
    }

    pub fn empty() -> anyhow::Result<()> {
        let items = os_limited::list()?;
        os_limited::purge_all(items)?;
        Ok(())
    }
}

#[cfg(not(any(
    windows,
    all(
        unix,
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android")
    )
)))]
mod bin {
    pub fn measure() -> (u64, u64) {
        (0, 0)
    }
    pub fn empty() -> anyhow::Result<()> {
        anyhow::bail!("emptying the Recycle Bin is not supported here")
    }
}

/// How much a category would free.
pub fn measure(cat: &Category) -> Found {
    let (mut bytes, mut files) = (0, 0);
    for place in &cat.places {
        if *place == Place::RecycleBin {
            let (b, f) = bin::measure();
            bytes += b;
            files += f;
        } else {
            for (_, size) in files_of(place) {
                bytes += size;
                files += 1;
            }
        }
    }
    Found {
        id: cat.id.into(),
        name: cat.name.into(),
        description: cat.description.into(),
        default_on: cat.default_on,
        needs_admin: cat.needs_admin,
        bytes,
        files,
    }
}

/// Remove empty folders under `dir` (never `dir` itself), deepest first.
fn remove_empty_dirs(dir: &Path) {
    let mut dirs: Vec<PathBuf> = WalkDir::new(dir)
        .min_depth(1)
        .follow_links(false)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_dir())
        .map(|e| e.into_path())
        .collect();
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    for d in dirs {
        let _ = fs::remove_dir(&d); // fails (and stays) unless empty
    }
}

/// Clean a category: delete what `measure` counted, skipping files in use.
pub fn clean(cat: &Category) -> Cleaned {
    let mut done = Cleaned::default();
    for place in &cat.places {
        if *place == Place::RecycleBin {
            let (bytes, files) = bin::measure();
            match bin::empty() {
                Ok(()) => {
                    done.bytes += bytes;
                    done.files += files;
                }
                Err(_) => done.skipped += files,
            }
            continue;
        }
        for (path, size) in files_of(place) {
            match fs::remove_file(&path) {
                Ok(()) => {
                    done.bytes += size;
                    done.files += 1;
                }
                Err(_) => done.skipped += 1,
            }
        }
        if let Place::Contents { dir, .. } = place {
            remove_empty_dirs(dir);
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("ferrosweep-clean-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn cat(places: Vec<Place>) -> Category {
        Category {
            id: "t",
            name: "t",
            description: "",
            default_on: true,
            needs_admin: false,
            places,
        }
    }

    #[test]
    fn cleans_old_files_and_empty_folders_only() {
        let dir = temp("age");
        fs::create_dir_all(dir.join("sub/deeper")).unwrap();
        fs::write(dir.join("new.tmp"), b"12345").unwrap();
        fs::write(dir.join("sub/deeper/old.tmp"), b"123").unwrap();
        fs::create_dir_all(dir.join("keep")).unwrap();
        fs::write(dir.join("keep/new.tmp"), b"1").unwrap();
        let two_days_ago = SystemTime::now() - Duration::from_secs(48 * 3600);
        fs::File::options()
            .write(true)
            .open(dir.join("sub/deeper/old.tmp"))
            .unwrap()
            .set_modified(two_days_ago)
            .unwrap();

        let c = cat(vec![Place::Contents {
            dir: dir.clone(),
            min_age: Some(TEMP_MIN_AGE),
        }]);
        let found = measure(&c);
        assert_eq!(
            (found.bytes, found.files),
            (3, 1),
            "only the old file counts"
        );
        assert_eq!(
            clean(&c),
            Cleaned {
                bytes: 3,
                files: 1,
                skipped: 0
            }
        );
        assert!(!dir.join("sub").exists(), "emptied folders go");
        assert!(dir.join("new.tmp").exists() && dir.join("keep/new.tmp").exists());
        assert!(dir.exists(), "the folder itself stays");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn matching_and_single_files() {
        let dir = temp("match");
        fs::write(dir.join("thumbcache_256.db"), b"1234").unwrap();
        fs::write(dir.join("thumbcache_idx.txt"), b"x").unwrap();
        fs::write(dir.join("other.db"), b"x").unwrap();
        fs::write(dir.join("MEMORY.DMP"), b"12").unwrap();
        let c = cat(vec![
            Place::Matching {
                dir: dir.clone(),
                prefix: "thumbcache_".into(),
                suffix: ".db".into(),
            },
            Place::File(dir.join("MEMORY.DMP")),
            Place::File(dir.join("missing.dmp")),
        ]);
        assert_eq!(measure(&c).bytes, 6);
        assert_eq!(clean(&c).files, 2);
        assert!(dir.join("thumbcache_idx.txt").exists() && dir.join("other.db").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn category_list_is_sane() {
        let cats = categories();
        assert!(cats
            .iter()
            .any(|c| c.id == "user-temp" && !c.places.is_empty()));
        let off: Vec<&str> = cats
            .iter()
            .filter(|c| !c.default_on)
            .map(|c| c.id)
            .collect();
        assert!(off.contains(&"recycle-bin") && off.contains(&"browsers"));
    }
}
