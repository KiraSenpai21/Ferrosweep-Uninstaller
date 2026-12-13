//! Disk usage: scan a folder or drive into a tree of sizes, and lay the
//! tree out as a treemap.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Each folder keeps its largest files as separate entries; the rest are
/// grouped, so a drive with millions of files still fits in memory.
const FILES_KEPT: usize = 100;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum Kind {
    Folder,
    File,
    /// Several small files of a folder, grouped.
    Grouped,
    /// A folder that could not be read (no permission).
    Unreadable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Node {
    pub name: String,
    pub kind: Kind,
    /// Bytes, including everything inside.
    pub size: u64,
    /// Number of files, including everything inside.
    pub files: u64,
    /// Largest first.
    pub children: Vec<Node>,
}

impl Node {
    fn leaf(name: String, kind: Kind, size: u64, files: u64) -> Self {
        Self {
            name,
            kind,
            size,
            files,
            children: Vec::new(),
        }
    }

    /// The node at `path` (child names from this node down).
    pub fn at(&self, path: &[String]) -> Option<&Node> {
        let mut n = self;
        for name in path {
            n = n.children.iter().find(|c| &c.name == name)?;
        }
        Some(n)
    }

    /// Take the node at `path` out of the tree (after it was deleted),
    /// updating the sizes and file counts above it. Returns its size.
    pub fn remove(&mut self, path: &[String]) -> Option<u64> {
        let (first, rest) = path.split_first()?;
        let i = self.children.iter().position(|c| &c.name == first)?;
        let (size, files) = if rest.is_empty() {
            let gone = self.children.remove(i);
            (gone.size, gone.files)
        } else {
            let child = &mut self.children[i];
            let before = child.files;
            let size = child.remove(rest)?;
            (size, before - child.files)
        };
        self.size -= size;
        self.files -= files;
        Some(size)
    }

    /// Lower-case file extension, for colouring files by type.
    pub fn extension(&self) -> Option<String> {
        (self.kind == Kind::File)
            .then(|| {
                self.name
                    .rsplit_once('.')
                    .map(|(_, e)| e.to_ascii_lowercase())
            })
            .flatten()
    }
}

/// Shared between a scan and whoever is watching it.
#[derive(Debug, Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    pub cancel: AtomicBool,
}

/// Scan `root` and everything under it, in parallel. Links and junctions
/// are not followed, so nothing is counted twice and loops are impossible.
pub fn scan(root: &Path, progress: &Progress) -> Node {
    let name = root.display().to_string();
    let mut node = scan_dir(root, progress);
    node.name = name;
    node
}

fn scan_dir(dir: &Path, progress: &Progress) -> Node {
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if progress.cancel.load(Ordering::Relaxed) {
        return Node::leaf(name, Kind::Folder, 0, 0);
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return Node::leaf(name, Kind::Unreadable, 0, 0);
    };
    let mut files: Vec<Node> = Vec::new();
    let mut dirs: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            dirs.push(entry.path());
        } else if let Ok(meta) = entry.metadata() {
            let size = meta.len();
            progress.files.fetch_add(1, Ordering::Relaxed);
            progress.bytes.fetch_add(size, Ordering::Relaxed);
            files.push(Node::leaf(
                entry.file_name().to_string_lossy().into_owned(),
                Kind::File,
                size,
                1,
            ));
        }
    }
    let mut children: Vec<Node> = dirs.par_iter().map(|d| scan_dir(d, progress)).collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.size));
    if files.len() > FILES_KEPT {
        let rest = files.split_off(FILES_KEPT);
        let size = rest.iter().map(|f| f.size).sum();
        children.push(Node::leaf(
            format!("{} smaller files", rest.len()),
            Kind::Grouped,
            size,
            rest.len() as u64,
        ));
    }
    children.extend(files);
    children.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));
    let size = children.iter().map(|c| c.size).sum();
    let count = children.iter().map(|c| c.files).sum();
    Node {
        name,
        kind: Kind::Folder,
        size,
        files: count,
        children,
    }
}

/// A rectangle in a treemap.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Squarified treemap: one rectangle per size, in the same order, filling
/// `area` with areas proportional to the sizes and shapes kept close to
/// square. `sizes` should be sorted largest first.
pub fn squarify(sizes: &[u64], area: Rect) -> Vec<Rect> {
    let total: f64 = sizes.iter().map(|&s| s as f64).sum();
    if total <= 0.0 || area.w <= 0.0 || area.h <= 0.0 {
        return vec![
            Rect {
                w: 0.0,
                h: 0.0,
                ..area
            };
            sizes.len()
        ];
    }
    let scale = f64::from(area.w) * f64::from(area.h) / total;
    let areas: Vec<f64> = sizes.iter().map(|&s| s as f64 * scale).collect();
    let mut out = Vec::with_capacity(sizes.len());
    let mut free = area;
    let mut i = 0;
    while i < areas.len() {
        let side = f64::from(free.w.min(free.h));
        // Grow the row while it makes the worst aspect ratio better.
        let mut end = i + 1;
        while end < areas.len() && worst(&areas[i..=end], side) <= worst(&areas[i..end], side) {
            end += 1;
        }
        let row = &areas[i..end];
        let row_sum: f64 = row.iter().sum();
        if free.w >= free.h {
            // Lay the row out as a column on the left.
            let width = if free.h > 0.0 {
                (row_sum / f64::from(free.h)) as f32
            } else {
                0.0
            };
            let mut y = free.y;
            for a in row {
                let h = if width > 0.0 {
                    (*a / f64::from(width)) as f32
                } else {
                    0.0
                };
                out.push(Rect {
                    x: free.x,
                    y,
                    w: width,
                    h,
                });
                y += h;
            }
            free = Rect {
                x: free.x + width,
                w: (free.w - width).max(0.0),
                ..free
            };
        } else {
            // Lay the row out along the top.
            let height = if free.w > 0.0 {
                (row_sum / f64::from(free.w)) as f32
            } else {
                0.0
            };
            let mut x = free.x;
            for a in row {
                let w = if height > 0.0 {
                    (*a / f64::from(height)) as f32
                } else {
                    0.0
                };
                out.push(Rect {
                    x,
                    y: free.y,
                    w,
                    h: height,
                });
                x += w;
            }
            free = Rect {
                y: free.y + height,
                h: (free.h - height).max(0.0),
                ..free
            };
        }
        i = end;
    }
    out
}

/// The worst (largest) aspect ratio in a row of areas laid along `side`.
fn worst(row: &[f64], side: f64) -> f64 {
    let sum: f64 = row.iter().sum();
    let (min, max) = row
        .iter()
        .fold((f64::MAX, 0.0f64), |(lo, hi), &a| (lo.min(a), hi.max(a)));
    if sum <= 0.0 || min <= 0.0 {
        return f64::MAX;
    }
    let s2 = side * side;
    (s2 * max / (sum * sum)).max(sum * sum / (s2 * min))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_sizes_and_groups_small_files() {
        let root = std::env::temp_dir().join(format!("ferrosweep-disk-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("big")).unwrap();
        fs::create_dir_all(root.join("many")).unwrap();
        fs::write(root.join("big/a.bin"), vec![0u8; 5000]).unwrap();
        fs::write(root.join("top.txt"), vec![0u8; 10]).unwrap();
        for i in 0..(FILES_KEPT + 5) {
            fs::write(root.join(format!("many/f{i}")), vec![0u8; 3]).unwrap();
        }
        let progress = Progress::default();
        let tree = scan(&root, &progress);
        let many_files = FILES_KEPT as u64 + 5;
        assert_eq!(tree.size, 5000 + 10 + 3 * many_files);
        assert_eq!(tree.files, 2 + many_files);
        assert_eq!(progress.files.load(Ordering::Relaxed), tree.files);
        assert_eq!(tree.children[0].name, "big", "largest first");
        let many = tree.at(&["many".to_string()]).unwrap();
        assert_eq!(many.children.len(), FILES_KEPT + 1);
        let grouped = many
            .children
            .iter()
            .find(|c| c.kind == Kind::Grouped)
            .unwrap();
        assert_eq!(grouped.files, 5);
        assert_eq!(
            tree.at(&["big".into(), "a.bin".into()])
                .unwrap()
                .extension()
                .as_deref(),
            Some("bin")
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn removing_updates_totals() {
        let file = |n: &str, s| Node::leaf(n.into(), Kind::File, s, 1);
        let mut tree = Node {
            name: "root".into(),
            kind: Kind::Folder,
            size: 70,
            files: 3,
            children: vec![
                Node {
                    name: "a".into(),
                    kind: Kind::Folder,
                    size: 60,
                    files: 2,
                    children: vec![file("x", 50), file("y", 10)],
                },
                file("z", 10),
            ],
        };
        assert_eq!(tree.remove(&["a".into(), "x".into()]), Some(50));
        assert_eq!((tree.size, tree.files), (20, 2));
        assert_eq!(tree.at(&["a".into()]).unwrap().size, 10);
        assert_eq!(tree.remove(&["a".into()]), Some(10));
        assert_eq!((tree.size, tree.files), (10, 1));
        assert_eq!(tree.remove(&["nope".into()]), None);
    }

    #[test]
    fn treemap_fills_the_area_proportionally() {
        let area = Rect {
            x: 10.0,
            y: 20.0,
            w: 600.0,
            h: 400.0,
        };
        let sizes = [500, 250, 120, 80, 30, 15, 5];
        let rects = squarify(&sizes, area);
        assert_eq!(rects.len(), sizes.len());
        let total: f32 = rects.iter().map(|r| r.w * r.h).sum();
        assert!((total - 600.0 * 400.0).abs() < 1.0, "{total}");
        for (r, &s) in rects.iter().zip(&sizes) {
            let expected = s as f32 / 1000.0 * 600.0 * 400.0;
            assert!((r.w * r.h - expected).abs() < 1.0, "{r:?} for {s}");
            assert!(
                r.x >= 9.99 && r.y >= 19.99 && r.x + r.w <= 610.01 && r.y + r.h <= 420.01,
                "{r:?}"
            );
            // Reasonably square.
            assert!(r.w / r.h < 6.0 && r.h / r.w < 6.0, "{r:?}");
        }
        assert!(squarify(&[0, 0], area).iter().all(|r| r.w == 0.0));
    }
}
