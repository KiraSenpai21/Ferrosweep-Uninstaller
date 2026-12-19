//! The Ferrosweep window: program list, details, the uninstall flow and
//! the backups page. Slow work runs on background threads and reports back
//! through a channel.

use super::backend::{Backend, UninstallOutcome};
use eframe::egui::{self, Align, Color32, Layout, RichText, Sense};
use egui_extras::{Column, TableBuilder};
use ferrosweep::backup::{Manifest, Report};
use ferrosweep::model::{Confidence, Hive, Icon, InstalledApp, Leftover, RestorePoint, ScanLevel};
use ferrosweep::ops::{find_app_for_exe, human_size};
use ferrosweep::settings::{ListFilter, Settings, Theme};
use ferrosweep::{cleaner, disk, startup, tweaks};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

const ACCENT: Color32 = Color32::from_rgb(0xD9, 0x6C, 0x2C);
const ERROR: Color32 = Color32::from_rgb(0xD0, 0x45, 0x45);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Programs,
    Startup,
    Disk,
    Tweaks,
    Backups,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DiskView {
    Usage,
    Cleaner,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortBy {
    Name,
    Publisher,
    Size,
    Date,
}

/// The dialog currently shown on top of the window.
enum Task {
    None,
    ConfirmUninstall(Vec<InstalledApp>),
    Busy {
        title: String,
        detail: String,
    },
    RestorePointFailed {
        apps: Vec<InstalledApp>,
        error: String,
    },
    /// Some uninstallers finished but their programs are still listed.
    StillInstalled {
        done: Vec<InstalledApp>,
        waiting: Vec<InstalledApp>,
    },
    Review {
        title: String,
        backup_name: String,
        items: Vec<Leftover>,
        selected: Vec<bool>,
        can_remove: bool,
        show_owner: bool,
    },
    Finished {
        title: String,
        lines: Vec<String>,
    },
    ForceForm {
        name: String,
        publisher: String,
        folder: String,
    },
    ConfirmDeleteBackup(Manifest),
    PickIntro,
    ConfirmRemoveStartup(Box<startup::Entry>),
    ConfirmTrash {
        path: Vec<String>,
        full: PathBuf,
        size: u64,
    },
    ConfirmClean {
        ids: Vec<String>,
        bytes: u64,
    },
    Picked {
        app: Box<InstalledApp>,
        exe: PathBuf,
    },
}

/// Results coming back from background threads.
enum Msg {
    Apps(Result<Vec<InstalledApp>, String>),
    RestorePoint {
        apps: Vec<InstalledApp>,
        result: Result<RestorePoint, String>,
    },
    Progress {
        title: String,
        detail: String,
    },
    Uninstalled(Vec<(InstalledApp, Result<UninstallOutcome, String>)>),
    Scanned {
        apps: Vec<InstalledApp>,
        items: Vec<Leftover>,
        can_remove: bool,
    },
    Removed {
        name: String,
        report: Result<Report, String>,
    },
    Backups(Result<Vec<Manifest>, String>),
    Restored {
        id: String,
        result: Result<Vec<String>, String>,
    },
    Deleted(Result<String, String>),
    Picked(Result<Option<PathBuf>, String>),
    Startup(Result<Vec<startup::Entry>, String>),
    /// A start-up entry was changed; the text says how.
    StartupChanged(Result<String, String>),
    DiskScanned {
        root: PathBuf,
        tree: disk::Node,
    },
    Trashed {
        path: Vec<String>,
        result: Result<(), String>,
    },
    CleanerFound(Vec<cleaner::Found>),
    Cleaned(cleaner::Cleaned),
    Icons(Vec<(String, Icon)>),
    Tweaks(Result<Vec<tweaks::Status>, String>),
    /// A tweak was applied or undone; the text says what happened.
    TweakChanged(Result<String, String>),
}

/// User actions collected while drawing, applied afterwards.
enum Action {
    Refresh,
    Select(String),
    Toggle(String),
    SetChecked(Vec<String>, bool),
    AskUninstall(Vec<InstalledApp>),
    Uninstall(Vec<InstalledApp>),
    ContinueWithoutRestorePoint(Vec<InstalledApp>),
    Forced(InstalledApp),
    ScanOnly(InstalledApp),
    CheckAgain,
    ContinueWithoutWaiting,
    ScanAnyway,
    Remove,
    CloseTask,
    OpenForceForm,
    SubmitForce,
    LoadBackups,
    Restore(String),
    AskDeleteBackup(Manifest),
    DeleteBackup(String),
    OpenFolder(PathBuf),
    Elevate,
    OpenPick,
    StartPick,
    LoadStartup,
    ToggleStartup(Box<startup::Entry>, bool),
    AskRemoveStartup(Box<startup::Entry>),
    RemoveStartup(Box<startup::Entry>),
    ApplyRecommendations(Vec<startup::Entry>),
    RevertRecommendations,
    LoadTweaks,
    ApplyTweak(&'static str),
    UndoTweak(&'static str),
    UndoAllTweaks,
    ExportCsv,
    ResetSettings,
    StartDiskScan,
    CancelDiskScan,
    DiskEnter(Vec<String>),
    DiskSelect(String),
    AskTrash(Vec<String>),
    Trash(Vec<String>),
    OpenDiskItem(PathBuf),
    MeasureCleaner,
    ToggleCleaner(String),
    AskClean,
    Clean(Vec<String>),
}

pub struct FerroApp {
    backend: Arc<dyn Backend>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    page: Page,
    apps: Vec<InstalledApp>,
    apps_error: Option<String>,
    loading: bool,
    filter: String,
    show_system: bool,
    list_filter: ListFilter,
    theme: Theme,
    /// Backup folder chosen in Settings (empty for the default).
    backup_dir_text: String,
    /// The settings as last saved, to notice changes.
    saved: Settings,
    /// Set to focus the search box (Ctrl+F).
    focus_search: bool,
    /// How many start-up entries "Apply recommendations" switched off.
    startup_revertable: usize,
    tweaks: Vec<tweaks::Status>,
    tweaks_error: Option<String>,
    tweaks_busy: bool,
    sort: (SortBy, bool),
    selected: Option<String>,
    /// Programs ticked for removal together.
    checked: BTreeSet<String>,
    level: ScanLevel,
    quiet: bool,
    restore_point: bool,
    task: Task,
    /// Things worth reporting at the end of the current uninstall.
    notes: Vec<String>,
    backups: Vec<Manifest>,
    backups_error: Option<String>,
    status: String,
    elevated: bool,
    logo: Option<egui::TextureHandle>,
    startup: Vec<startup::Entry>,
    startup_error: Option<String>,
    startup_loading: bool,
    disk_view: DiskView,
    disk_roots: Vec<PathBuf>,
    disk_root_pick: usize,
    disk_tree: Option<disk::Node>,
    disk_root: Option<PathBuf>,
    /// Folder being shown, as child names from the scanned root.
    disk_path: Vec<String>,
    disk_selected: Option<String>,
    disk_progress: Option<Arc<disk::Progress>>,
    disk_started: Option<Instant>,
    cleaner_found: Vec<cleaner::Found>,
    cleaner_on: BTreeSet<String>,
    cleaner_loading: bool,
    /// Program icons by program key, and which programs were asked for.
    icons: HashMap<String, egui::TextureHandle>,
    icons_requested: HashSet<String>,
}

fn app_key(a: &InstalledApp) -> String {
    match &a.registry_key {
        Some(k) => k.to_string(),
        None => a.id.clone(),
    }
}

fn format_install_date(d: &str) -> String {
    if d.len() == 8 && d.chars().all(|c| c.is_ascii_digit()) {
        format!("{}-{}-{}", &d[..4], &d[4..6], &d[6..])
    } else {
        d.to_string()
    }
}

/// Unix seconds to "YYYY-MM-DD HH:MM" (UTC).
fn format_unix(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60
    )
}

fn confidence_color(c: Confidence) -> Color32 {
    match c {
        Confidence::High => Color32::from_rgb(0x3F, 0xA3, 0x5B),
        Confidence::Medium => Color32::from_rgb(0xD8, 0xA2, 0x2A),
        Confidence::Low => Color32::from_rgb(0x8A, 0x8F, 0x98),
    }
}

fn level_label(l: ScanLevel) -> &'static str {
    match l {
        ScanLevel::Quick => "Quick: only certain matches",
        ScanLevel::Standard => "Standard (recommended)",
        ScanLevel::Deep => "Deep: also loose matches",
    }
}

fn primary_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).color(Color32::WHITE).strong()).fill(ACCENT))
}

/// Name for a cleanup of one or several programs.
fn batch_name(apps: &[InstalledApp]) -> String {
    match apps {
        [one] => one.name.clone(),
        many => {
            let names: Vec<&str> = many.iter().map(|a| a.name.as_str()).collect();
            format!("{} programs: {}", many.len(), names.join(", "))
        }
    }
}

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

impl FerroApp {
    pub fn new(cc: &eframe::CreationContext<'_>, backend: Arc<dyn Backend>) -> Self {
        let saved = if backend.is_demo() {
            Settings::default()
        } else {
            Settings::load()
        };
        cc.egui_ctx.set_theme(theme_preference(saved.theme));
        let ctx = &cc.egui_ctx;
        ctx.global_style_mut(|style| {
            style.spacing.item_spacing = egui::vec2(8.0, 6.0);
            style.spacing.button_padding = egui::vec2(10.0, 5.0);
        });
        let (tx, rx) = channel();
        let elevated = backend.is_elevated();
        let mut app = Self {
            backend,
            tx,
            rx,
            page: Page::Programs,
            apps: Vec::new(),
            apps_error: None,
            loading: false,
            filter: String::new(),
            show_system: saved.show_system,
            list_filter: saved.list_filter,
            theme: saved.theme,
            backup_dir_text: saved
                .backup_dir
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            focus_search: false,
            startup_revertable: 0,
            tweaks: Vec::new(),
            tweaks_error: None,
            tweaks_busy: false,
            sort: (SortBy::Name, true),
            selected: None,
            checked: BTreeSet::new(),
            level: saved.scan_level,
            quiet: saved.quiet,
            restore_point: saved.restore_point,
            saved: saved.clone(),
            task: Task::None,
            notes: Vec::new(),
            backups: Vec::new(),
            backups_error: None,
            status: String::new(),
            elevated,
            logo: eframe::icon_data::from_png_bytes(super::ICON_PNG)
                .ok()
                .map(|icon| {
                    let image = egui::ColorImage::from_rgba_unmultiplied(
                        [icon.width as usize, icon.height as usize],
                        &icon.rgba,
                    );
                    ctx.load_texture("logo", image, egui::TextureOptions::LINEAR)
                }),
            startup: Vec::new(),
            startup_error: None,
            startup_loading: false,
            disk_view: DiskView::Usage,
            disk_roots: Vec::new(),
            disk_root_pick: 0,
            disk_tree: None,
            disk_root: None,
            disk_path: Vec::new(),
            disk_selected: None,
            disk_progress: None,
            disk_started: None,
            cleaner_found: Vec::new(),
            cleaner_on: BTreeSet::new(),
            cleaner_loading: false,
            icons: HashMap::new(),
            icons_requested: HashSet::new(),
        };
        app.refresh(ctx);
        app
    }

    /// Run `job` on a background thread. It can report progress through
    /// the function it is given; its result comes back as a message.
    fn spawn(
        &self,
        ctx: &egui::Context,
        job: impl FnOnce(&dyn Backend, &dyn Fn(String, String)) -> Msg + Send + 'static,
    ) {
        let backend = self.backend.clone();
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let progress = |title: String, detail: String| {
                let _ = tx.send(Msg::Progress { title, detail });
                ctx.request_repaint();
            };
            let msg = job(&*backend, &progress);
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    fn refresh(&mut self, ctx: &egui::Context) {
        self.loading = true;
        self.spawn(ctx, |b, _| Msg::Apps(b.list_apps().map_err(err)));
    }

    fn measure_cleaner(&mut self, ctx: &egui::Context) {
        self.cleaner_loading = true;
        self.spawn(ctx, |b, _| Msg::CleanerFound(b.cleaner_measure()));
    }

    /// Full path of an item of the scanned tree.
    fn disk_full_path(&self, path: &[String]) -> Option<PathBuf> {
        let mut p = self.disk_root.clone()?;
        for name in path {
            p.push(name);
        }
        Some(p)
    }

    fn load_tweaks(&mut self, ctx: &egui::Context) {
        self.tweaks_busy = true;
        self.spawn(ctx, |b, _| Msg::Tweaks(b.tweaks().map_err(err)));
    }

    /// The settings as they are now in the window.
    fn current_settings(&self) -> Settings {
        let dir = self.backup_dir_text.trim();
        Settings {
            theme: self.theme,
            scan_level: self.level,
            quiet: self.quiet,
            restore_point: self.restore_point,
            show_system: self.show_system,
            list_filter: self.list_filter,
            backup_dir: (!dir.is_empty()).then(|| PathBuf::from(dir)),
        }
    }

    fn load_startup(&mut self, ctx: &egui::Context) {
        self.startup_loading = true;
        self.spawn(ctx, |b, _| Msg::Startup(b.list_startup().map_err(err)));
    }

    fn load_backups(&mut self, ctx: &egui::Context) {
        self.spawn(ctx, |b, _| Msg::Backups(b.backups().map_err(err)));
    }

    fn finish(&mut self, title: &str, mut lines: Vec<String>) {
        lines.append(&mut self.notes);
        self.task = Task::Finished {
            title: title.into(),
            lines,
        };
    }

    /// Step 1 of uninstalling: the restore point, if wanted.
    fn begin_uninstall(&mut self, ctx: &egui::Context, apps: Vec<InstalledApp>) {
        self.notes.clear();
        if !self.restore_point {
            return self.run_uninstallers(ctx, apps);
        }
        self.task = Task::Busy {
            title: "Creating a System Restore point".into(),
            detail: "Windows is saving the current state of the system, so you can roll back if an uninstaller breaks something. This can take a minute.".into(),
        };
        let desc = format!("Ferrosweep: before removing {}", batch_name(&apps));
        self.spawn(ctx, move |b, _| {
            let result = b.create_restore_point(&desc).map_err(err);
            Msg::RestorePoint { apps, result }
        });
    }

    /// Step 2: run each program's uninstaller in turn.
    fn run_uninstallers(&mut self, ctx: &egui::Context, apps: Vec<InstalledApp>) {
        self.task = Task::Busy {
            title: "Uninstalling".into(),
            detail: String::new(),
        };
        let quiet = self.quiet;
        self.spawn(ctx, move |b, progress| {
            let total = apps.len();
            let mut results = Vec::new();
            for (n, app) in apps.into_iter().enumerate() {
                let title = if total > 1 {
                    format!("Uninstalling {} ({} of {total})", app.name, n + 1)
                } else {
                    format!("Uninstalling {}", app.name)
                };
                progress(title, "Running the program's own uninstaller. Answer its questions if it shows a window.".into());
                let result = b.uninstall(&app, quiet).map_err(err);
                results.push((app, result));
            }
            Msg::Uninstalled(results)
        });
    }

    /// Step 3: look for what the programs left behind.
    fn start_scan(&mut self, ctx: &egui::Context, apps: Vec<InstalledApp>, can_remove: bool) {
        self.task = Task::Busy {
            title: format!("Scanning for leftovers of {}", batch_name(&apps)),
            detail: format!(
                "{} scan of program folders, user data and the registry…",
                level_label(self.level)
            ),
        };
        let level = self.level;
        self.spawn(ctx, move |b, _| {
            let items = b.scan(&apps, level);
            Msg::Scanned {
                apps,
                items,
                can_remove,
            }
        });
    }

    fn handle(&mut self, ctx: &egui::Context, msg: Msg) {
        match msg {
            Msg::Apps(Ok(apps)) => {
                self.loading = false;
                self.apps_error = None;
                self.apps = apps;
                let keys: BTreeSet<String> = self.apps.iter().map(app_key).collect();
                self.checked.retain(|k| keys.contains(k));
                if self.selected.as_ref().is_some_and(|k| !keys.contains(k)) {
                    self.selected = None;
                }
                // Load the icons of programs not seen before, in the background.
                let wanted: Vec<InstalledApp> = self
                    .apps
                    .iter()
                    .filter(|a| self.icons_requested.insert(app_key(a)))
                    .cloned()
                    .collect();
                if !wanted.is_empty() {
                    self.spawn(ctx, move |b, _| {
                        Msg::Icons(
                            wanted
                                .iter()
                                .filter_map(|a| Some((app_key(a), b.app_icon(a)?)))
                                .collect(),
                        )
                    });
                }
            }
            Msg::Icons(list) => {
                for (key, icon) in list {
                    let image = egui::ColorImage::from_rgba_unmultiplied(
                        [icon.width as usize, icon.height as usize],
                        &icon.rgba,
                    );
                    let texture = ctx.load_texture(
                        format!("icon:{key}"),
                        image,
                        egui::TextureOptions::LINEAR,
                    );
                    self.icons.insert(key, texture);
                }
            }
            Msg::Apps(Err(e)) => {
                self.loading = false;
                self.apps_error = Some(e);
            }
            Msg::RestorePoint { apps, result } => match result {
                Ok(RestorePoint::Created) => {
                    self.status = "System Restore point created.".into();
                    self.run_uninstallers(ctx, apps);
                }
                Ok(RestorePoint::Skipped(why)) => {
                    self.status = format!("Windows kept its recent restore point instead of making a new one ({why}).");
                    self.run_uninstallers(ctx, apps);
                }
                Err(error) => self.task = Task::RestorePointFailed { apps, error },
            },
            Msg::Progress { title, detail } => {
                if matches!(self.task, Task::Busy { .. }) {
                    self.task = Task::Busy { title, detail };
                }
            }
            Msg::Uninstalled(results) => {
                let mut done = Vec::new();
                let mut waiting = Vec::new();
                for (app, result) in results {
                    match result {
                        Ok(o) if o.command.is_none() => {
                            self.notes.push(format!(
                                "{} has no uninstaller registered; its traces were looked for directly.",
                                app.name
                            ));
                            done.push(app);
                        }
                        Ok(o) => {
                            self.status = format!(
                                "Uninstaller of {} finished (exit code {}).",
                                app.name,
                                o.exit_code.map_or("unknown".into(), |c| c.to_string())
                            );
                            if o.gone {
                                done.push(app);
                            } else {
                                waiting.push(app);
                            }
                        }
                        Err(e) => self.notes.push(format!(
                            "The uninstaller of {} could not be started ({e}). \"Forced uninstall\" can still remove its traces.",
                            app.name
                        )),
                    }
                }
                if !waiting.is_empty() {
                    self.task = Task::StillInstalled { done, waiting };
                } else if !done.is_empty() {
                    self.start_scan(ctx, done, true);
                } else {
                    self.finish("Nothing was uninstalled", Vec::new());
                    self.refresh(ctx);
                }
            }
            Msg::Scanned {
                apps,
                items,
                can_remove,
            } => {
                if items.is_empty() {
                    self.finish(
                        "All clean",
                        vec![format!("No leftovers of {} were found.", batch_name(&apps))],
                    );
                    self.refresh(ctx);
                } else {
                    let selected = items
                        .iter()
                        .map(|l| l.confidence >= Confidence::Medium)
                        .collect();
                    let title = match apps.as_slice() {
                        [one] => format!("Leftovers of {}", one.name),
                        many => format!("Leftovers of {} programs", many.len()),
                    };
                    self.task = Task::Review {
                        title,
                        backup_name: batch_name(&apps),
                        show_owner: apps.len() > 1,
                        items,
                        selected,
                        can_remove,
                    };
                }
            }
            Msg::Removed { name, report } => {
                let lines = match report {
                    Ok(r) => {
                        let mut lines = vec![format!(
                            "Removed {} item(s) left behind by {name}.",
                            r.removed
                        )];
                        for (what, why) in &r.failed {
                            lines.push(format!("Could not remove {what}: {why}"));
                        }
                        if let Some(id) = &r.backup_id {
                            lines.push(format!(
                                "A backup was kept ({id}). You can undo this on the Backups page."
                            ));
                        }
                        lines
                    }
                    Err(e) => vec![format!("Removal failed: {e}")],
                };
                self.finish("Cleanup finished", lines);
                self.refresh(ctx);
                self.load_backups(ctx);
            }
            Msg::Backups(r) => match r {
                Ok(b) => {
                    self.backups = b;
                    self.backups_error = None;
                }
                Err(e) => self.backups_error = Some(e),
            },
            Msg::Restored { id, result } => {
                match result {
                    Ok(errors) if errors.is_empty() => self.finish(
                        "Restored",
                        vec![format!("Everything from backup {id} is back in place.")],
                    ),
                    Ok(errors) => self.finish("Restored with problems", errors),
                    Err(e) => self.finish("Restore failed", vec![e]),
                }
                self.load_backups(ctx);
                self.refresh(ctx);
            }
            Msg::Deleted(r) => {
                self.status = match r {
                    Ok(id) => format!("Deleted backup {id}."),
                    Err(e) => format!("Could not delete the backup: {e}"),
                };
                self.load_backups(ctx);
            }
            Msg::Startup(r) => {
                self.startup_loading = false;
                match r {
                    Ok(list) => {
                        self.startup = list;
                        self.startup_error = None;
                    }
                    Err(e) => self.startup_error = Some(e),
                }
                self.startup_revertable = self.backend.startup_revertable();
            }
            Msg::Tweaks(r) => {
                self.tweaks_busy = false;
                match r {
                    Ok(list) => {
                        self.tweaks = list;
                        self.tweaks_error = None;
                    }
                    Err(e) => self.tweaks_error = Some(e),
                }
            }
            Msg::TweakChanged(r) => {
                match r {
                    Ok(text) => self.status = text,
                    Err(e) => self.finish("The tweak could not be changed", vec![e]),
                }
                self.load_tweaks(ctx);
            }
            Msg::StartupChanged(r) => {
                match r {
                    Ok(text) => self.status = text,
                    Err(e) => self.finish("Could not change the start-up entry", vec![e]),
                }
                self.load_startup(ctx);
            }
            Msg::DiskScanned { root, tree } => {
                let cancelled = self
                    .disk_progress
                    .take()
                    .is_some_and(|p| p.cancel.load(std::sync::atomic::Ordering::Relaxed));
                let secs = self
                    .disk_started
                    .take()
                    .map_or(0.0, |t| t.elapsed().as_secs_f32());
                self.status = if cancelled {
                    "Scan cancelled; showing what was counted so far.".into()
                } else {
                    format!(
                        "Scanned {} in {} files ({secs:.1} s).",
                        human_size(tree.size),
                        tree.files
                    )
                };
                self.disk_root = Some(root);
                self.disk_tree = Some(tree);
                self.disk_path.clear();
                self.disk_selected = None;
            }
            Msg::Trashed { path, result } => match result {
                Ok(()) => {
                    let freed = self
                        .disk_tree
                        .as_mut()
                        .and_then(|t| t.remove(&path))
                        .unwrap_or(0);
                    self.disk_selected = None;
                    self.finish(
                        "Moved to the Recycle Bin",
                        vec![format!(
                            "{} ({}) is in the Recycle Bin. Empty the Recycle Bin (Quick cleaner) to free the space.",
                            path.last().map(String::as_str).unwrap_or(""),
                            human_size(freed)
                        )],
                    );
                }
                Err(e) => self.finish("Could not move it to the Recycle Bin", vec![e]),
            },
            Msg::CleanerFound(found) => {
                self.cleaner_loading = false;
                if self.cleaner_found.is_empty() {
                    self.cleaner_on = found
                        .iter()
                        .filter(|f| f.default_on)
                        .map(|f| f.id.clone())
                        .collect();
                }
                self.cleaner_found = found;
            }
            Msg::Cleaned(done) => {
                let mut lines = vec![format!(
                    "Freed {} ({} files).",
                    human_size(done.bytes),
                    done.files
                )];
                if done.skipped > 0 {
                    lines.push(format!(
                        "{} files were in use or protected and were left alone. Closing programs (or running Ferrosweep as administrator) lets more be cleaned.",
                        done.skipped
                    ));
                }
                self.finish("Cleanup finished", lines);
                self.measure_cleaner(ctx);
            }
            Msg::Picked(result) => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                match result {
                    Ok(None) => {
                        self.task = Task::None;
                        self.status = "Picking a window was cancelled.".into();
                    }
                    Ok(Some(exe)) => match find_app_for_exe(&self.apps, &exe) {
                        Some(i) => {
                            let app = self.apps[i].clone();
                            self.selected = Some(app_key(&app));
                            self.task = Task::Picked { app: Box::new(app), exe };
                        }
                        None => self.finish(
                            "No installed program found",
                            vec![
                                format!("That window belongs to {}.", exe.display()),
                                "It is not in the list of installed programs. If it was already deleted, use \"Clean up a deleted program…\" to remove its traces.".into(),
                            ],
                        ),
                    },
                    Err(e) => self.finish("Could not identify the window", vec![e]),
                }
            }
        }
    }

    fn apply(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::Refresh => self.refresh(ctx),
            Action::Select(k) => self.selected = Some(k),
            Action::Toggle(k) => {
                if !self.checked.remove(&k) {
                    self.checked.insert(k);
                }
            }
            Action::SetChecked(keys, on) => {
                for k in keys {
                    if on {
                        self.checked.insert(k);
                    } else {
                        self.checked.remove(&k);
                    }
                }
            }
            Action::AskUninstall(apps) => self.task = Task::ConfirmUninstall(apps),
            Action::Uninstall(apps) => self.begin_uninstall(ctx, apps),
            Action::ContinueWithoutRestorePoint(apps) => {
                self.notes
                    .push("No System Restore point was created.".into());
                self.run_uninstallers(ctx, apps)
            }
            Action::Forced(app) => {
                self.notes.clear();
                self.start_scan(ctx, vec![app], true)
            }
            Action::ScanOnly(app) => {
                self.notes.clear();
                self.start_scan(ctx, vec![app], false)
            }
            Action::CheckAgain => {
                let Task::StillInstalled { done, waiting } = &mut self.task else {
                    return;
                };
                let (still, gone): (Vec<_>, Vec<_>) = waiting
                    .drain(..)
                    .partition(|a| self.backend.is_still_installed(a));
                done.extend(gone);
                *waiting = still;
                if waiting.is_empty() {
                    let done = std::mem::take(done);
                    self.start_scan(ctx, done, true);
                } else {
                    self.status =
                        format!("{} program(s) still appear to be installed.", waiting.len());
                }
            }
            Action::ContinueWithoutWaiting => {
                let Task::StillInstalled { done, waiting } =
                    std::mem::replace(&mut self.task, Task::None)
                else {
                    return;
                };
                let names: Vec<&str> = waiting.iter().map(|a| a.name.as_str()).collect();
                self.notes.push(format!(
                    "Still installed, so their leftovers were left alone: {}.",
                    names.join(", ")
                ));
                if done.is_empty() {
                    self.finish("Nothing was uninstalled", Vec::new());
                    self.refresh(ctx);
                } else {
                    self.start_scan(ctx, done, true);
                }
            }
            Action::ScanAnyway => {
                let Task::StillInstalled { mut done, waiting } =
                    std::mem::replace(&mut self.task, Task::None)
                else {
                    return;
                };
                done.extend(waiting);
                self.start_scan(ctx, done, true);
            }
            Action::Remove => {
                let Task::Review {
                    backup_name,
                    items,
                    selected,
                    ..
                } = std::mem::replace(&mut self.task, Task::None)
                else {
                    return;
                };
                let chosen: Vec<Leftover> = items
                    .into_iter()
                    .zip(selected)
                    .filter_map(|(l, s)| s.then_some(l))
                    .collect();
                self.task = Task::Busy {
                    title: format!("Removing {} item(s)", chosen.len()),
                    detail: "Backing up each item, then removing it…".into(),
                };
                self.spawn(ctx, move |b, _| {
                    let report = b.remove(&backup_name, &chosen).map_err(err);
                    Msg::Removed {
                        name: backup_name,
                        report,
                    }
                });
            }
            Action::CloseTask => self.task = Task::None,
            Action::OpenForceForm => {
                self.task = Task::ForceForm {
                    name: String::new(),
                    publisher: String::new(),
                    folder: String::new(),
                }
            }
            Action::SubmitForce => {
                let Task::ForceForm {
                    name,
                    publisher,
                    folder,
                } = std::mem::replace(&mut self.task, Task::None)
                else {
                    return;
                };
                let publisher = Some(publisher.trim()).filter(|p| !p.is_empty());
                let folder = Some(folder.trim())
                    .filter(|p| !p.is_empty())
                    .map(PathBuf::from);
                let app = InstalledApp::manual(name.trim(), publisher, folder);
                self.notes.clear();
                self.start_scan(ctx, vec![app], true);
            }
            Action::LoadBackups => self.load_backups(ctx),
            Action::Restore(id) => {
                self.notes.clear();
                self.task = Task::Busy {
                    title: "Restoring".into(),
                    detail: format!("Putting back everything from {id}…"),
                };
                self.spawn(ctx, move |b, _| {
                    let result = b.restore(&id).map_err(err);
                    Msg::Restored { id, result }
                });
            }
            Action::AskDeleteBackup(m) => self.task = Task::ConfirmDeleteBackup(m),
            Action::DeleteBackup(id) => {
                self.task = Task::None;
                self.spawn(ctx, move |b, _| {
                    Msg::Deleted(b.delete_backup(&id).map(|_| id).map_err(err))
                });
            }
            Action::OpenFolder(p) => open_folder(&p),
            Action::Elevate => {
                if super::restart_elevated() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                } else {
                    self.status = "Could not restart as administrator.".into();
                }
            }
            Action::OpenPick => self.task = Task::PickIntro,
            Action::LoadStartup => self.load_startup(ctx),
            Action::ApplyRecommendations(entries) => {
                self.spawn(ctx, move |b, _| {
                    Msg::StartupChanged(b.apply_startup_recommendations(&entries).map_err(err).map(
                        |n| {
                            format!(
                                "Switched off {n} start-up entr{}. \"Revert\" turns them back on.",
                                if n == 1 { "y" } else { "ies" }
                            )
                        },
                    ))
                });
            }
            Action::RevertRecommendations => {
                self.spawn(ctx, |b, _| {
                    Msg::StartupChanged(b.revert_startup_recommendations().map_err(err).map(|n| {
                        format!(
                            "Turned {n} start-up entr{} back on.",
                            if n == 1 { "y" } else { "ies" }
                        )
                    }))
                });
            }
            Action::LoadTweaks => self.load_tweaks(ctx),
            Action::ApplyTweak(id) => {
                self.tweaks_busy = true;
                self.spawn(ctx, move |b, _| {
                    let name = tweaks::catalog()
                        .iter()
                        .find(|t| t.id == id)
                        .map_or(id, |t| t.name);
                    Msg::TweakChanged(
                        b.apply_tweak(id)
                            .map_err(err)
                            .map(|_| format!("Applied: {name}. Undo puts the old settings back.")),
                    )
                });
            }
            Action::UndoTweak(id) => {
                self.tweaks_busy = true;
                self.spawn(ctx, move |b, _| {
                    let name = tweaks::catalog()
                        .iter()
                        .find(|t| t.id == id)
                        .map_or(id, |t| t.name);
                    Msg::TweakChanged(
                        b.undo_tweak(id)
                            .map_err(err)
                            .map(|_| format!("Undone: {name}. The previous settings are back.")),
                    )
                });
            }
            Action::UndoAllTweaks => {
                let ids: Vec<&'static str> = self
                    .tweaks
                    .iter()
                    .filter(|s| s.undoable)
                    .map(|s| s.tweak.id)
                    .collect();
                self.tweaks_busy = true;
                self.spawn(ctx, move |b, _| {
                    let mut errors = Vec::new();
                    for id in ids.iter().rev() {
                        if let Err(e) = b.undo_tweak(id) {
                            errors.push(format!("{id}: {e:#}"));
                        }
                    }
                    Msg::TweakChanged(if errors.is_empty() {
                        Ok(format!(
                            "Undid {} tweak(s); the previous settings are back.",
                            ids.len()
                        ))
                    } else {
                        Err(errors.join("\n"))
                    })
                });
            }
            Action::ExportCsv => {
                let visible: Vec<InstalledApp> = self
                    .visible_apps()
                    .into_iter()
                    .map(|i| self.apps[i].clone())
                    .collect();
                let csv = ferrosweep::ops::programs_csv(&visible);
                let folder = std::env::var_os("USERPROFILE")
                    .or_else(|| std::env::var_os("HOME"))
                    .map(|h| PathBuf::from(h).join("Documents"))
                    .filter(|d| d.is_dir())
                    .unwrap_or_else(std::env::temp_dir);
                let path = folder.join(format!(
                    "Ferrosweep programs {}.csv",
                    format_unix(now_unix()).get(..10).unwrap_or("list")
                ));
                if self.backend.is_demo() {
                    self.finish(
                        "Export list",
                        vec![format!(
                            "In demo mode nothing is saved. A real export would go to {}.",
                            path.display()
                        )],
                    );
                } else {
                    // A byte order mark so Excel reads names with accents correctly.
                    match std::fs::write(
                        &path,
                        [b"\xEF\xBB\xBF".as_slice(), csv.as_bytes()].concat(),
                    ) {
                        Ok(()) => {
                            self.finish(
                                "List exported",
                                vec![format!("{} programs saved to {}. Open it with Excel or any spreadsheet app.", visible.len(), path.display())],
                            );
                            open_folder(&folder);
                        }
                        Err(e) => self.finish(
                            "Could not export the list",
                            vec![format!("{}: {e}", path.display())],
                        ),
                    }
                }
            }
            Action::ResetSettings => {
                let d = Settings::default();
                self.theme = d.theme;
                self.level = d.scan_level;
                self.quiet = d.quiet;
                self.restore_point = d.restore_point;
                self.show_system = d.show_system;
                self.list_filter = d.list_filter;
                self.backup_dir_text.clear();
                self.status = "Settings reset to their defaults.".into();
            }
            Action::StartDiskScan => {
                let Some(root) = self.disk_roots.get(self.disk_root_pick).cloned() else {
                    return;
                };
                let progress = Arc::new(disk::Progress::default());
                self.disk_progress = Some(progress.clone());
                self.disk_started = Some(Instant::now());
                self.spawn(ctx, move |b, _| {
                    let tree = b.scan_disk(&root, &progress);
                    Msg::DiskScanned { root, tree }
                });
            }
            Action::CancelDiskScan => {
                if let Some(p) = &self.disk_progress {
                    p.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            Action::DiskEnter(path) => {
                self.disk_path = path;
                self.disk_selected = None;
            }
            Action::DiskSelect(name) => self.disk_selected = Some(name),
            Action::AskTrash(path) => {
                let size = self
                    .disk_tree
                    .as_ref()
                    .and_then(|t| t.at(&path))
                    .map_or(0, |n| n.size);
                if let Some(full) = self.disk_full_path(&path) {
                    self.task = Task::ConfirmTrash { path, full, size };
                }
            }
            Action::Trash(path) => {
                let Some(full) = self.disk_full_path(&path) else {
                    return;
                };
                self.task = Task::Busy {
                    title: "Moving to the Recycle Bin".into(),
                    detail: full.display().to_string(),
                };
                self.spawn(ctx, move |b, _| Msg::Trashed {
                    result: b.move_to_trash(&full).map_err(err),
                    path,
                });
            }
            Action::OpenDiskItem(p) => open_folder(&p),
            Action::MeasureCleaner => self.measure_cleaner(ctx),
            Action::ToggleCleaner(id) => {
                if !self.cleaner_on.remove(&id) {
                    self.cleaner_on.insert(id);
                }
            }
            Action::AskClean => {
                let picked: Vec<&cleaner::Found> = self
                    .cleaner_found
                    .iter()
                    .filter(|f| self.cleaner_on.contains(&f.id) && f.bytes > 0)
                    .collect();
                let bytes = picked.iter().map(|f| f.bytes).sum();
                let ids = picked.iter().map(|f| f.id.clone()).collect();
                self.task = Task::ConfirmClean { ids, bytes };
            }
            Action::Clean(ids) => {
                self.notes.clear();
                self.task = Task::Busy {
                    title: "Cleaning".into(),
                    detail: "Deleting temporary files and caches. Files in use are skipped.".into(),
                };
                self.spawn(ctx, move |b, _| Msg::Cleaned(b.cleaner_clean(&ids)));
            }
            Action::ToggleStartup(entry, on) => {
                self.spawn(ctx, move |b, _| {
                    let r = b.set_startup_enabled(&entry, on).map_err(err).map(|_| {
                        if on {
                            format!("{} will start with Windows again.", entry.name)
                        } else {
                            format!("{} will no longer start with Windows.", entry.name)
                        }
                    });
                    Msg::StartupChanged(r)
                });
            }
            Action::AskRemoveStartup(entry) => self.task = Task::ConfirmRemoveStartup(entry),
            Action::RemoveStartup(entry) => {
                self.task = Task::None;
                self.spawn(ctx, move |b, _| {
                    let r = b.remove_startup(&entry).map_err(err).and_then(|report| {
                        match (report.failed.first(), report.backup_id) {
                            (Some((what, why)), _) => {
                                Err(format!("Could not remove {what}: {why}"))
                            }
                            (None, Some(id)) => {
                                Ok(format!("Removed {} (backup {id}).", entry.name))
                            }
                            (None, None) => Ok(format!("{} was already gone.", entry.name)),
                        }
                    });
                    Msg::StartupChanged(r)
                });
            }
            Action::StartPick => {
                self.notes.clear();
                self.task = Task::Busy {
                    title: "Click a window of the program to remove".into(),
                    detail: "Ferrosweep is minimized until you click. Press Esc to cancel.".into(),
                };
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                self.spawn(ctx, |b, _| Msg::Picked(b.pick_window().map_err(err)));
            }
        }
    }

    fn visible_apps(&self) -> Vec<usize> {
        let f = self.filter.to_lowercase();
        let mut idx: Vec<usize> = (0..self.apps.len())
            .filter(|&i| {
                let a = &self.apps[i];
                (self.show_system || !a.is_system)
                    && match self.list_filter {
                        ListFilter::All => true,
                        ListFilter::Desktop => a.store.is_none(),
                        ListFilter::Store => a.store.is_some(),
                    }
                    && (f.is_empty()
                        || a.name.to_lowercase().contains(&f)
                        || a.publisher
                            .as_deref()
                            .is_some_and(|p| p.to_lowercase().contains(&f)))
            })
            .collect();
        let (by, asc) = self.sort;
        idx.sort_by(|&x, &y| {
            let (a, b) = (&self.apps[x], &self.apps[y]);
            let o = match by {
                SortBy::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortBy::Publisher => a
                    .publisher
                    .as_deref()
                    .unwrap_or("")
                    .to_lowercase()
                    .cmp(&b.publisher.as_deref().unwrap_or("").to_lowercase()),
                SortBy::Size => a.estimated_size_kb.cmp(&b.estimated_size_kb),
                SortBy::Date => a.install_date.cmp(&b.install_date),
            };
            if asc {
                o
            } else {
                o.reverse()
            }
        });
        idx
    }

    // ------------------------------------------------------------ drawing

    fn top_bar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if let Some(logo) = &self.logo {
                ui.image((logo.id(), egui::vec2(26.0, 26.0)));
            }
            ui.label(RichText::new("Ferrosweep").size(20.0).strong().color(ACCENT));
            ui.add_space(16.0);
            for (page, label) in [
                (Page::Programs, "Programs"),
                (Page::Startup, "Startup"),
                (Page::Disk, "Disk"),
                (Page::Tweaks, "Tweaks"),
                (Page::Backups, "Backups"),
                (Page::Settings, "Settings"),
            ] {
                if ui.selectable_label(self.page == page, RichText::new(label).size(15.0)).clicked() {
                    self.page = page;
                    if page == Page::Backups {
                        actions.push(Action::LoadBackups);
                    }
                    if page == Page::Startup {
                        actions.push(Action::LoadStartup);
                    }
                    if page == Page::Disk && self.disk_roots.is_empty() {
                        self.disk_roots = self.backend.disk_roots();
                    }
                    if page == Page::Tweaks {
                        actions.push(Action::LoadTweaks);
                    }
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.backend.is_demo() {
                    ui.label(RichText::new("DEMO MODE: nothing is changed").color(Color32::from_rgb(0x4C, 0x8B, 0xF5)).strong());
                } else if self.elevated {
                    ui.label(RichText::new("Administrator").color(confidence_color(Confidence::High)));
                } else {
                    if cfg!(windows) && ui.button("Restart as administrator").clicked() {
                        actions.push(Action::Elevate);
                    }
                    ui.label(RichText::new("Not administrator: programs installed for all users can't be fully removed")
                        .color(confidence_color(Confidence::Medium)));
                }
            });
        });
        ui.add_space(4.0);
    }

    fn details_panel(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let selected = self
            .selected
            .as_ref()
            .and_then(|k| self.apps.iter().find(|a| app_key(a) == *k))
            .cloned();
        let Some(app) = selected else {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Select a program").size(16.0).weak());
                ui.label(RichText::new("Double-click one to uninstall it.").weak());
            });
            return;
        };
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            app_badge(ui, self.icons.get(&app_key(&app)), &app.name, 32.0);
            ui.add(egui::Label::new(RichText::new(&app.name).size(18.0).strong()).wrap());
        });
        if let Some(p) = &app.publisher {
            ui.label(RichText::new(p).weak());
        }
        ui.add_space(8.0);
        let dash = || "-".to_string();
        egui::Grid::new("details")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                let mut row = |k: &str, v: String| {
                    ui.label(RichText::new(k).weak());
                    ui.add(egui::Label::new(v).wrap());
                    ui.end_row();
                };
                row("Version", app.version.clone().unwrap_or_else(dash));
                row(
                    "Size",
                    app.estimated_size_kb
                        .map(|k| human_size(k * 1024))
                        .unwrap_or_else(dash),
                );
                row(
                    "Installed",
                    app.install_date
                        .as_deref()
                        .map(format_install_date)
                        .unwrap_or_else(dash),
                );
                row(
                    "For",
                    match app.registry_key.as_ref().map(|k| k.hive) {
                        Some(Hive::LocalMachine) => "All users".into(),
                        Some(Hive::CurrentUser) => "This user".into(),
                        None if app.store.is_some() => "This user".into(),
                        None => dash(),
                    },
                );
                row(
                    "Folder",
                    app.install_location
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(dash),
                );
                row(
                    "Installer",
                    if app.store.is_some() {
                        "Microsoft Store app".into()
                    } else if app.is_msi {
                        "Windows Installer (MSI)".into()
                    } else {
                        "Own uninstaller".into()
                    },
                );
                if let Some(pkg) = &app.store {
                    row("Package", pkg.family_name.clone());
                }
                row(
                    "Registry",
                    app.registry_key
                        .as_ref()
                        .map(|k| k.to_string())
                        .unwrap_or_else(dash),
                );
            });
        if let Some(dir) = &app.install_location {
            if ui.link("Open install folder").clicked() {
                actions.push(Action::OpenFolder(dir.clone()));
            }
        }
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Leftover scan:");
            egui::ComboBox::from_id_salt("level")
                .selected_text(level_label(self.level))
                .show_ui(ui, |ui| {
                    for l in [ScanLevel::Quick, ScanLevel::Standard, ScanLevel::Deep] {
                        ui.selectable_value(&mut self.level, l, level_label(l));
                    }
                });
        });
        ui.add_space(8.0);
        let full = egui::vec2(ui.available_width(), 32.0);
        if ui
            .add_sized(
                full,
                egui::Button::new(
                    RichText::new("Uninstall")
                        .color(Color32::WHITE)
                        .strong()
                        .size(15.0),
                )
                .fill(ACCENT),
            )
            .clicked()
        {
            actions.push(Action::AskUninstall(vec![app.clone()]));
        }
        if ui
            .add_sized(full, egui::Button::new("Forced uninstall"))
            .on_hover_text("Skip the program's own uninstaller and remove everything it installed. Use when its uninstaller is broken or missing.")
            .clicked()
        {
            actions.push(Action::Forced(app.clone()));
        }
        if ui
            .add_sized(full, egui::Button::new("Scan leftovers only"))
            .on_hover_text(
                "See what the program has spread across the system without changing anything.",
            )
            .clicked()
        {
            actions.push(Action::ScanOnly(app.clone()));
        }
    }

    fn programs_page(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            let search = ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text("Search (Ctrl+F)")
                    .desired_width(230.0),
            );
            if std::mem::take(&mut self.focus_search) {
                search.request_focus();
            }
            egui::ComboBox::from_id_salt("list_filter")
                .selected_text(filter_label(self.list_filter))
                .show_ui(ui, |ui| {
                    for f in [ListFilter::All, ListFilter::Desktop, ListFilter::Store] {
                        ui.selectable_value(&mut self.list_filter, f, filter_label(f));
                    }
                });
            if ui.button("Refresh").clicked() {
                actions.push(Action::Refresh);
            }
            if ui
                .button("Pick a window…")
                .on_hover_text("Find a program by clicking one of its windows")
                .clicked()
            {
                actions.push(Action::OpenPick);
            }
            if ui
                .button("Clean up a deleted program…")
                .on_hover_text("Remove the traces of a program that is no longer listed")
                .clicked()
            {
                actions.push(Action::OpenForceForm);
            }
            if self.loading {
                ui.spinner();
            }
        });
        // Always shown, so the list does not jump when the first box is ticked.
        let picked: Vec<InstalledApp> = self
            .apps
            .iter()
            .filter(|a| self.checked.contains(&app_key(a)))
            .cloned()
            .collect();
        ui.horizontal(|ui| {
            if picked.is_empty() {
                ui.label(
                    RichText::new("Tick several programs to uninstall them in one go.").weak(),
                );
            } else {
                if primary_button(ui, &format!("Uninstall {} ticked", picked.len())).clicked() {
                    actions.push(Action::AskUninstall(picked.clone()));
                }
                if ui.button("Untick all").clicked() {
                    actions.push(Action::SetChecked(
                        picked.iter().map(app_key).collect(),
                        false,
                    ));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .button("Export list…")
                    .on_hover_text(
                        "Save the programs shown as a spreadsheet (CSV) in your Documents folder",
                    )
                    .clicked()
                {
                    actions.push(Action::ExportCsv);
                }
            });
        });
        ui.add_space(4.0);
        if let Some(e) = &self.apps_error {
            ui.add_space(20.0);
            ui.colored_label(
                Color32::from_rgb(0xD0, 0x45, 0x45),
                format!("Could not read the installed programs: {e}"),
            );
            if !cfg!(windows) {
                ui.label("Ferrosweep works on Windows. To look around the interface here, start it with --demo.");
            }
            return;
        }
        let visible = self.visible_apps();
        let total_kb: u64 = visible
            .iter()
            .filter_map(|&i| self.apps[i].estimated_size_kb)
            .sum();
        let mut header = |ui: &mut egui::Ui, label: &str, by: SortBy| {
            let arrow = if self.sort.0 == by {
                if self.sort.1 {
                    " ⏶"
                } else {
                    " ⏷"
                }
            } else {
                ""
            };
            if ui
                .add(
                    egui::Button::new(RichText::new(format!("{label}{arrow}")).strong())
                        .frame(false),
                )
                .clicked()
            {
                self.sort = if self.sort.0 == by {
                    (by, !self.sort.1)
                } else {
                    (by, true)
                };
            }
        };
        let available = ui.available_height() - 24.0;
        let selected = self.selected.clone();
        let checked = &self.checked;
        let visible_keys: Vec<String> = visible.iter().map(|&i| app_key(&self.apps[i])).collect();
        let all_ticked =
            !visible_keys.is_empty() && visible_keys.iter().all(|k| checked.contains(k));
        TableBuilder::new(ui)
            .id_salt("programs")
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::exact(24.0))
            .column(Column::remainder().at_least(220.0).clip(true))
            .column(Column::initial(110.0).at_least(60.0).clip(true))
            .column(Column::initial(190.0).at_least(80.0).clip(true))
            .column(Column::initial(80.0).at_least(60.0))
            .column(Column::initial(95.0).at_least(70.0))
            .max_scroll_height(available)
            .header(24.0, |mut row| {
                row.col(|ui| {
                    let mut all = all_ticked;
                    if ui
                        .add(egui::Checkbox::without_text(&mut all))
                        .on_hover_text("Tick every program shown")
                        .changed()
                    {
                        actions.push(Action::SetChecked(visible_keys.clone(), all));
                    }
                });
                row.col(|ui| header(ui, "Name", SortBy::Name));
                row.col(|ui| {
                    ui.label(RichText::new("Version").strong());
                });
                row.col(|ui| header(ui, "Publisher", SortBy::Publisher));
                row.col(|ui| header(ui, "Size", SortBy::Size));
                row.col(|ui| header(ui, "Installed", SortBy::Date));
            })
            .body(|body| {
                body.rows(24.0, visible.len(), |mut row| {
                    let a = &self.apps[visible[row.index()]];
                    let key = app_key(a);
                    row.set_selected(selected.as_deref() == Some(key.as_str()));
                    row.col(|ui| {
                        let mut on = checked.contains(&key);
                        if ui.add(egui::Checkbox::without_text(&mut on)).changed() {
                            actions.push(Action::Toggle(key.clone()));
                        }
                    });
                    row.col(|ui| {
                        app_badge(ui, self.icons.get(&key), &a.name, 18.0);
                        if a.store.is_some() {
                            ui.add(
                                egui::Label::new(
                                    RichText::new("Store")
                                        .small()
                                        .color(Color32::from_rgb(0x4C, 0x8B, 0xF5)),
                                )
                                .selectable(false),
                            )
                            .on_hover_text("Microsoft Store app: removed by Windows itself");
                        }
                        ui.add(egui::Label::new(&a.name).truncate().selectable(false));
                    });
                    row.col(|ui| {
                        ui.add(
                            egui::Label::new(a.version.as_deref().unwrap_or(""))
                                .truncate()
                                .selectable(false),
                        );
                    });
                    row.col(|ui| {
                        ui.add(
                            egui::Label::new(a.publisher.as_deref().unwrap_or(""))
                                .truncate()
                                .selectable(false),
                        );
                    });
                    row.col(|ui| {
                        ui.add(
                            egui::Label::new(
                                a.estimated_size_kb
                                    .map(|k| human_size(k * 1024))
                                    .unwrap_or_default(),
                            )
                            .selectable(false),
                        );
                    });
                    row.col(|ui| {
                        ui.add(
                            egui::Label::new(
                                a.install_date
                                    .as_deref()
                                    .map(format_install_date)
                                    .unwrap_or_default(),
                            )
                            .selectable(false),
                        );
                    });
                    let resp = row.response();
                    if resp.double_clicked() {
                        actions.push(Action::Select(key.clone()));
                        actions.push(Action::AskUninstall(vec![a.clone()]));
                    } else if resp.clicked() {
                        actions.push(Action::Select(key));
                    }
                });
            });
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!(
                "{} program(s), {} in total",
                visible.len(),
                human_size(total_kb * 1024)
            ))
            .weak(),
        );
    }

    fn startup_page(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            ui.label("Programs that start with Windows. Untick one to stop it starting (it stays installed); remove broken entries whose program is gone.");
        });
        ui.horizontal(|ui| {
            if ui.button("Refresh").clicked() {
                actions.push(Action::LoadStartup);
            }
            if self.startup_loading {
                ui.spinner();
            }
            let off = self.startup.iter().filter(|e| !e.enabled).count();
            let missing = self.startup.iter().filter(|e| e.missing).count();
            ui.label(
                RichText::new(format!(
                    "{} entries, {off} switched off",
                    self.startup.len()
                ))
                .weak(),
            );
            if missing > 0 {
                ui.colored_label(ERROR, format!("{missing} with a missing program"));
            }
        });
        ui.add_space(4.0);
        if let Some(e) = &self.startup_error {
            ui.colored_label(ERROR, format!("Could not read the start-up entries: {e}"));
            return;
        }
        self.startup_recommendations(ui, actions);
        let available = ui.available_height();
        TableBuilder::new(ui)
            .id_salt("startup")
            .striped(true)
            .resizable(true)
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::exact(34.0))
            .column(Column::initial(220.0).at_least(120.0).clip(true))
            .column(Column::initial(200.0).at_least(100.0).clip(true))
            .column(Column::remainder().at_least(200.0).clip(true))
            .column(Column::exact(80.0))
            .max_scroll_height(available)
            .header(24.0, |mut row| {
                for h in ["On", "Name", "Where", "Command", ""] {
                    row.col(|ui| {
                        ui.label(RichText::new(h).strong());
                    });
                }
            })
            .body(|body| {
                body.rows(28.0, self.startup.len(), |mut row| {
                    let e = &self.startup[row.index()];
                    row.col(|ui| {
                        let mut on = e.enabled;
                        let tip = if e.can_toggle() {
                            "Start with Windows"
                        } else {
                            "Runs once at the next start; it can only be removed"
                        };
                        if ui
                            .add_enabled(e.can_toggle(), egui::Checkbox::without_text(&mut on))
                            .on_hover_text(tip)
                            .changed()
                        {
                            actions.push(Action::ToggleStartup(Box::new(e.clone()), on));
                        }
                    });
                    row.col(|ui| {
                        let name = RichText::new(e.name.as_str());
                        ui.add(
                            egui::Label::new(if e.enabled { name } else { name.weak() }).truncate(),
                        );
                    });
                    row.col(|ui| {
                        ui.add(egui::Label::new(e.location()).truncate());
                    });
                    row.col(|ui| {
                        if e.missing {
                            ui.colored_label(ERROR, "Program missing").on_hover_text(
                                "The file it starts no longer exists. Removing the entry is safe.",
                            );
                        }
                        ui.add(
                            egui::Label::new(RichText::new(e.command.as_str()).weak()).truncate(),
                        )
                        .on_hover_text(e.command.as_str());
                    });
                    row.col(|ui| {
                        if e.can_remove() && ui.button("Remove").clicked() {
                            actions.push(Action::AskRemoveStartup(Box::new(e.clone())));
                        }
                    });
                });
            });
    }

    fn disk_page(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            if ui
                .selectable_label(
                    self.disk_view == DiskView::Usage,
                    RichText::new("Disk usage").size(15.0),
                )
                .clicked()
            {
                self.disk_view = DiskView::Usage;
            }
            if ui
                .selectable_label(
                    self.disk_view == DiskView::Cleaner,
                    RichText::new("Quick cleaner").size(15.0),
                )
                .clicked()
            {
                self.disk_view = DiskView::Cleaner;
                if self.cleaner_found.is_empty() && !self.cleaner_loading {
                    actions.push(Action::MeasureCleaner);
                }
            }
        });
        ui.separator();
        match self.disk_view {
            DiskView::Usage => self.disk_usage(ui, actions),
            DiskView::Cleaner => self.cleaner_view(ui, actions),
        }
    }

    fn disk_usage(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            ui.label("Drive:");
            let label = |p: &PathBuf| p.display().to_string();
            let current = self
                .disk_roots
                .get(self.disk_root_pick)
                .map(label)
                .unwrap_or_default();
            let scanning = self.disk_progress.is_some();
            ui.add_enabled_ui(!scanning, |ui| {
                egui::ComboBox::from_id_salt("disk_root")
                    .selected_text(current)
                    .show_ui(ui, |ui| {
                        for (i, r) in self.disk_roots.iter().enumerate() {
                            ui.selectable_value(&mut self.disk_root_pick, i, label(r));
                        }
                    });
            });
            if let Some(p) = &self.disk_progress {
                use std::sync::atomic::Ordering;
                ui.spinner();
                let secs = self.disk_started.map_or(0.0, |t| t.elapsed().as_secs_f32());
                ui.label(format!(
                    "{} files, {} so far ({secs:.0} s)",
                    p.files.load(Ordering::Relaxed),
                    human_size(p.bytes.load(Ordering::Relaxed))
                ));
                if ui.button("Cancel").clicked() {
                    actions.push(Action::CancelDiskScan);
                }
            } else if primary_button(ui, "Scan").clicked() {
                actions.push(Action::StartDiskScan);
            }
        });
        ui.add_space(4.0);
        let Some(tree) = &self.disk_tree else {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("Pick a drive and click Scan to see what takes up space.")
                        .size(15.0)
                        .weak(),
                );
                ui.label(
                    RichText::new(
                        "Large folders and files show up first; click a folder to look inside.",
                    )
                    .weak(),
                );
            });
            return;
        };
        // Breadcrumb.
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(!self.disk_path.is_empty(), egui::Button::new("Up"))
                .clicked()
            {
                let mut up = self.disk_path.clone();
                up.pop();
                actions.push(Action::DiskEnter(up));
            }
            if ui.link(tree.name.as_str()).clicked() {
                actions.push(Action::DiskEnter(Vec::new()));
            }
            for i in 0..self.disk_path.len() {
                ui.label("›");
                if ui.link(self.disk_path[i].as_str()).clicked() {
                    actions.push(Action::DiskEnter(self.disk_path[..=i].to_vec()));
                }
            }
        });
        let Some(node) = tree.at(&self.disk_path) else {
            return;
        };
        ui.label(
            RichText::new(format!("{} in {} files", human_size(node.size), node.files)).weak(),
        );
        let total_w = ui.available_width();
        let height = ui.available_height() - 40.0;
        let list_w = (total_w * 0.46).max(320.0);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(list_w, height),
                Layout::top_down(Align::LEFT),
                |ui| {
                    ui.set_min_size(egui::vec2(list_w, height));
                    ui.set_max_width(list_w);
                    self.disk_list(ui, node, actions);
                },
            );
            ui.add_space(6.0);
            let map_w = ui.available_width();
            self.treemap(ui, node, egui::vec2(map_w, height), actions);
        });
        // Actions for the selected item.
        ui.horizontal(|ui| {
            let selected = self.disk_selected.as_ref().and_then(|n| node.children.iter().find(|c| &c.name == n));
            match selected {
                Some(item) if matches!(item.kind, disk::Kind::File | disk::Kind::Folder) => {
                    let mut path = self.disk_path.clone();
                    path.push(item.name.clone());
                    ui.label(RichText::new(format!("{}  ({})", item.name, human_size(item.size))).strong());
                    if ui.button("Show in Explorer").clicked() {
                        let full = self.disk_full_path(&path);
                        let target = if item.kind == disk::Kind::Folder { full } else { full.and_then(|f| f.parent().map(PathBuf::from)) };
                        if let Some(t) = target {
                            actions.push(Action::OpenDiskItem(t));
                        }
                    }
                    if ui.button("Move to Recycle Bin…").clicked() {
                        actions.push(Action::AskTrash(path));
                    }
                }
                _ => {
                    ui.label(RichText::new("Select a file or folder to open or delete it. Double-click a folder (or click it in the map) to look inside.").weak());
                }
            }
        });
    }

    fn disk_list(&self, ui: &mut egui::Ui, node: &disk::Node, actions: &mut Vec<Action>) {
        let total = node.size.max(1);
        TableBuilder::new(ui)
            .id_salt("disk_list")
            .striped(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::remainder().at_least(140.0).clip(true))
            .column(Column::exact(78.0))
            .column(Column::exact(96.0))
            .column(Column::exact(62.0))
            .header(22.0, |mut row| {
                for h in ["Name", "Size", "Share", "Files"] {
                    row.col(|ui| {
                        ui.label(RichText::new(h).strong());
                    });
                }
            })
            .body(|body| {
                body.rows(22.0, node.children.len(), |mut row| {
                    let c = &node.children[row.index()];
                    row.set_selected(self.disk_selected.as_deref() == Some(c.name.as_str()));
                    row.col(|ui| {
                        let (dot, _) =
                            ui.allocate_exact_size(egui::vec2(10.0, 10.0), Sense::hover());
                        ui.painter().rect_filled(dot, 2.0, node_color(c, 0));
                        let text = match c.kind {
                            disk::Kind::Unreadable => {
                                RichText::new(format!("{} (no access)", c.name)).weak()
                            }
                            disk::Kind::Grouped => RichText::new(c.name.as_str()).italics(),
                            _ => RichText::new(c.name.as_str()),
                        };
                        ui.add(egui::Label::new(text).truncate().selectable(false));
                    });
                    row.col(|ui| {
                        ui.add(egui::Label::new(human_size(c.size)).selectable(false));
                    });
                    row.col(|ui| {
                        let (bar, _) =
                            ui.allocate_exact_size(egui::vec2(88.0, 10.0), Sense::hover());
                        ui.painter()
                            .rect_filled(bar, 2.0, ui.visuals().faint_bg_color);
                        let mut fill = bar;
                        fill.set_width(bar.width() * (c.size as f32 / total as f32));
                        ui.painter().rect_filled(fill, 2.0, ACCENT);
                    });
                    row.col(|ui| {
                        ui.add(egui::Label::new(c.files.to_string()).selectable(false));
                    });
                    let resp = row.response();
                    if resp.double_clicked() && c.kind == disk::Kind::Folder {
                        let mut p = self.disk_path.clone();
                        p.push(c.name.clone());
                        actions.push(Action::DiskEnter(p));
                    } else if resp.clicked() {
                        actions.push(Action::DiskSelect(c.name.clone()));
                    }
                });
            });
    }

    /// The folder as nested rectangles (area = size), several levels deep
    /// while there is room.
    fn treemap(
        &self,
        ui: &mut egui::Ui,
        node: &disk::Node,
        size: egui::Vec2,
        actions: &mut Vec<Action>,
    ) {
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);
        let mut hovered: Vec<&disk::Node> = Vec::new();
        draw_treemap(&painter, node, rect, 0, resp.hover_pos(), &mut hovered);
        let Some(top) = hovered.first() else { return };
        let names: Vec<&str> = hovered.iter().map(|n| n.name.as_str()).collect();
        let last = hovered.last().unwrap_or(top);
        resp.clone().on_hover_text_at_pointer(format!(
            "{}\n{} · {} files",
            names.join(" › "),
            human_size(last.size),
            last.files
        ));
        if resp.clicked() {
            if top.kind == disk::Kind::Folder {
                let mut p = self.disk_path.clone();
                p.push(top.name.clone());
                actions.push(Action::DiskEnter(p));
            } else {
                actions.push(Action::DiskSelect(top.name.clone()));
            }
        }
    }

    fn cleaner_view(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.label("Temporary files, caches and other junk that Windows and programs recreate when needed. Files in use are skipped. Cleaned files are deleted for good.");
        ui.add_space(4.0);
        let selected: u64 = self
            .cleaner_found
            .iter()
            .filter(|f| self.cleaner_on.contains(&f.id))
            .map(|f| f.bytes)
            .sum();
        ui.horizontal(|ui| {
            if ui.button("Scan again").clicked() {
                actions.push(Action::MeasureCleaner);
            }
            if self.cleaner_loading {
                ui.spinner();
                ui.label("Measuring…");
            }
            if ui
                .add_enabled(
                    selected > 0 && !self.cleaner_loading,
                    egui::Button::new(
                        RichText::new(format!("Clean {}", human_size(selected)))
                            .color(Color32::WHITE)
                            .strong(),
                    )
                    .fill(ACCENT),
                )
                .clicked()
            {
                actions.push(Action::AskClean);
            }
        });
        ui.add_space(6.0);
        let elevated = self.elevated;
        TableBuilder::new(ui)
            .id_salt("cleaner")
            .striped(true)
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::exact(28.0))
            .column(Column::remainder().at_least(300.0).clip(true))
            .column(Column::exact(90.0))
            .column(Column::exact(80.0))
            .header(22.0, |mut row| {
                for h in ["", "What", "Size", "Files"] {
                    row.col(|ui| {
                        ui.label(RichText::new(h).strong());
                    });
                }
            })
            .body(|mut body| {
                for f in &self.cleaner_found {
                    body.row(44.0, |mut row| {
                        row.col(|ui| {
                            let mut on = self.cleaner_on.contains(&f.id);
                            if ui.add(egui::Checkbox::without_text(&mut on)).changed() {
                                actions.push(Action::ToggleCleaner(f.id.clone()));
                            }
                        });
                        row.col(|ui| {
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(f.name.as_str()).strong());
                                    if f.needs_admin && !elevated {
                                        ui.label(
                                            RichText::new("partly needs administrator")
                                                .small()
                                                .color(confidence_color(Confidence::Medium)),
                                        );
                                    }
                                });
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(f.description.as_str()).small().weak(),
                                    )
                                    .truncate(),
                                );
                            });
                        });
                        row.col(|ui| {
                            let size = RichText::new(human_size(f.bytes));
                            ui.label(if f.bytes == 0 {
                                size.weak()
                            } else {
                                size.strong()
                            });
                        });
                        row.col(|ui| {
                            ui.label(f.files.to_string());
                        });
                    });
                }
            });
    }

    /// Entries that usually don't need to start with Windows, with one-click
    /// apply and revert.
    fn startup_recommendations(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let recs: Vec<(&startup::Entry, &str)> = self
            .startup
            .iter()
            .filter_map(|e| startup::recommendation(e).map(|why| (e, why)))
            .collect();
        if recs.is_empty() && self.startup_revertable == 0 {
            return;
        }
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("Recommendations").strong());
                if recs.is_empty() {
                    ui.label(RichText::new("Nothing else to switch off.").weak());
                } else {
                    ui.label(
                        RichText::new(format!(
                            "{} entr{} usually don't need to start with Windows",
                            recs.len(),
                            if recs.len() == 1 { "y" } else { "ies" }
                        ))
                        .weak(),
                    );
                    if primary_button(ui, &format!("Switch off all {}", recs.len()))
                        .on_hover_text("They stay installed and can be turned back on with Revert")
                        .clicked()
                    {
                        actions.push(Action::ApplyRecommendations(
                            recs.iter().map(|(e, _)| (*e).clone()).collect(),
                        ));
                    }
                }
                if ui
                    .add_enabled(
                        self.startup_revertable > 0,
                        egui::Button::new(format!("Revert ({})", self.startup_revertable)),
                    )
                    .on_hover_text("Turn back on everything switched off from here")
                    .clicked()
                {
                    actions.push(Action::RevertRecommendations);
                }
            });
            egui::ScrollArea::vertical()
                .id_salt("recs")
                .max_height(130.0)
                .show(ui, |ui| {
                    for (e, why) in &recs {
                        ui.horizontal(|ui| {
                            if ui.small_button("Switch off").clicked() {
                                actions.push(Action::ApplyRecommendations(vec![(*e).clone()]));
                            }
                            ui.label(RichText::new(e.name.as_str()).strong());
                            ui.label(RichText::new(*why).weak());
                        });
                    }
                });
        });
        ui.add_space(6.0);
    }

    fn tweaks_page(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.label("Common Windows settings that make a PC quicker or more private. Each one saves the settings it changes first, so Undo puts them back exactly.");
        ui.horizontal(|ui| {
            if ui.button("Refresh").clicked() {
                actions.push(Action::LoadTweaks);
            }
            let undoable = self.tweaks.iter().filter(|s| s.undoable).count();
            if ui
                .add_enabled(
                    undoable > 0 && !self.tweaks_busy,
                    egui::Button::new(format!("Undo all ({undoable})")),
                )
                .on_hover_text("Put back the previous settings of every tweak applied here")
                .clicked()
            {
                actions.push(Action::UndoAllTweaks);
            }
            if self.tweaks_busy {
                ui.spinner();
            }
        });
        ui.add_space(4.0);
        if let Some(e) = &self.tweaks_error {
            ui.colored_label(ERROR, e.as_str());
            return;
        }
        let elevated = self.elevated;
        let busy = self.tweaks_busy;
        egui::ScrollArea::vertical()
            .id_salt("tweaks")
            .show(ui, |ui| {
                for cat in [
                    tweaks::Category::Performance,
                    tweaks::Category::Privacy,
                    tweaks::Category::Explorer,
                ] {
                    let rows: Vec<&tweaks::Status> = self
                        .tweaks
                        .iter()
                        .filter(|s| s.tweak.category == cat)
                        .collect();
                    if rows.is_empty() {
                        continue;
                    }
                    ui.add_space(6.0);
                    ui.label(RichText::new(cat.label()).size(16.0).strong());
                    for s in rows {
                        let t = s.tweak;
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(t.name).strong());
                                let (text, color) = match s.state {
                                    tweaks::State::Applied => {
                                        ("Applied", confidence_color(Confidence::High))
                                    }
                                    tweaks::State::Partly => {
                                        ("Partly applied", confidence_color(Confidence::Medium))
                                    }
                                    tweaks::State::NotApplied => {
                                        ("Not applied", confidence_color(Confidence::Low))
                                    }
                                };
                                ui.label(RichText::new(text).small().color(color));
                                ui.label(
                                    RichText::new(format!("Takes effect {}", t.applies))
                                        .small()
                                        .weak(),
                                );
                                if t.needs_admin {
                                    ui.label(
                                        RichText::new("needs administrator")
                                            .small()
                                            .color(confidence_color(Confidence::Medium)),
                                    );
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if s.undoable
                                        && ui
                                            .add_enabled(!busy, egui::Button::new("Undo"))
                                            .clicked()
                                    {
                                        actions.push(Action::UndoTweak(t.id));
                                    }
                                    let can = !busy && (elevated || !t.needs_admin);
                                    if s.state != tweaks::State::Applied {
                                        let resp = ui.add_enabled(
                                            can,
                                            egui::Button::new(
                                                RichText::new("Apply").color(Color32::WHITE),
                                            )
                                            .fill(ACCENT),
                                        );
                                        let resp = if t.needs_admin && !elevated {
                                            resp.on_disabled_hover_text(
                                                "Restart Ferrosweep as administrator to apply this",
                                            )
                                        } else {
                                            resp
                                        };
                                        if resp.clicked() {
                                            actions.push(Action::ApplyTweak(t.id));
                                        }
                                    } else if !s.undoable {
                                        ui.label(
                                            RichText::new("Already set (not by Ferrosweep)")
                                                .small()
                                                .weak(),
                                        );
                                    }
                                });
                            });
                            ui.add(egui::Label::new(RichText::new(t.description).weak()).wrap());
                        });
                    }
                }
            });
    }

    fn settings_page(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        if self.backend.is_demo() {
            ui.colored_label(
                Color32::from_rgb(0x4C, 0x8B, 0xF5),
                "Demo mode: settings work but aren't saved.",
            );
        }
        egui::ScrollArea::vertical()
            .id_salt("settings")
            .show(ui, |ui| {
                let section = |ui: &mut egui::Ui, title: &str| {
                    ui.add_space(10.0);
                    ui.label(RichText::new(title).size(16.0).strong());
                    ui.add_space(2.0);
                };
                section(ui, "Appearance");
                ui.horizontal(|ui| {
                    ui.label("Theme:");
                    for (t, label) in [
                        (Theme::System, "Same as Windows"),
                        (Theme::Light, "Light"),
                        (Theme::Dark, "Dark"),
                    ] {
                        ui.radio_value(&mut self.theme, t, label);
                    }
                });

                section(ui, "Uninstalling");
                ui.horizontal(|ui| {
                    ui.label("Leftover scan:");
                    egui::ComboBox::from_id_salt("settings_level")
                        .selected_text(level_label(self.level))
                        .show_ui(ui, |ui| {
                            for l in [ScanLevel::Quick, ScanLevel::Standard, ScanLevel::Deep] {
                                ui.selectable_value(&mut self.level, l, level_label(l));
                            }
                        });
                });
                ui.checkbox(
                    &mut self.restore_point,
                    "Create a System Restore point before uninstalling",
                );
                ui.checkbox(
                    &mut self.quiet,
                    "Run uninstallers silently when the program supports it",
                );

                section(ui, "Programs list");
                ui.checkbox(&mut self.show_system, "Show system components and updates");
                ui.horizontal(|ui| {
                    ui.label("Show:");
                    for f in [ListFilter::All, ListFilter::Desktop, ListFilter::Store] {
                        ui.radio_value(&mut self.list_filter, f, filter_label(f));
                    }
                });

                section(ui, "Backups");
                ui.label(
                    RichText::new("Everything Ferrosweep removes is backed up here first.").weak(),
                );
                ui.horizontal(|ui| {
                    ui.label("Folder:");
                    let default = ferrosweep::backup::backup_root();
                    ui.add(
                        egui::TextEdit::singleline(&mut self.backup_dir_text)
                            .hint_text(default.display().to_string())
                            .desired_width(420.0),
                    );
                    if ui.button("Use default").clicked() {
                        self.backup_dir_text.clear();
                    }
                    if ui.button("Open").clicked() {
                        let dir = if self.backup_dir_text.trim().is_empty() {
                            default
                        } else {
                            PathBuf::from(self.backup_dir_text.trim())
                        };
                        let _ = std::fs::create_dir_all(&dir);
                        actions.push(Action::OpenFolder(dir));
                    }
                });
                ui.label(
                    RichText::new(
                        "Existing backups stay where they are; new ones go to the folder set here.",
                    )
                    .small()
                    .weak(),
                );

                section(ui, "Keyboard shortcuts");
                for (keys, what) in [
                    ("Ctrl+F", "search the Programs list"),
                    ("F5", "refresh the current page"),
                    ("Delete", "uninstall the selected program"),
                    ("Esc", "close a dialog"),
                ] {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(keys).strong().monospace());
                        ui.label(what);
                    });
                }

                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if ui.button("Reset to defaults").clicked() {
                        actions.push(Action::ResetSettings);
                    }
                    ui.label(
                        RichText::new(format!(
                            "Saved in {}",
                            ferrosweep::settings::config_dir().display()
                        ))
                        .small()
                        .weak(),
                    );
                });
            });
    }

    /// Keyboard shortcuts, when no dialog is open.
    fn shortcuts(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if !matches!(self.task, Task::None) {
            return;
        }
        let typing = ctx.egui_wants_keyboard_input();
        let (find, refresh, delete) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::F),
                i.consume_key(egui::Modifiers::NONE, egui::Key::F5),
                !typing && i.consume_key(egui::Modifiers::NONE, egui::Key::Delete),
            )
        });
        if find {
            self.page = Page::Programs;
            self.focus_search = true;
        }
        if refresh {
            actions.push(match self.page {
                Page::Startup => Action::LoadStartup,
                Page::Tweaks => Action::LoadTweaks,
                Page::Backups => Action::LoadBackups,
                Page::Disk => Action::MeasureCleaner,
                _ => Action::Refresh,
            });
        }
        if delete && self.page == Page::Programs {
            if let Some(app) = self
                .selected
                .as_ref()
                .and_then(|k| self.apps.iter().find(|a| app_key(a) == *k))
            {
                actions.push(Action::AskUninstall(vec![app.clone()]));
            }
        }
    }

    fn backups_page(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.label("Everything Ferrosweep removes is backed up first. Restore a cleanup to put its files and registry entries back.");
        ui.add_space(6.0);
        if let Some(e) = &self.backups_error {
            ui.colored_label(Color32::from_rgb(0xD0, 0x45, 0x45), e);
            return;
        }
        if self.backups.is_empty() {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| ui.label(RichText::new("No backups yet.").weak()));
            return;
        }
        TableBuilder::new(ui)
            .id_salt("backups")
            .striped(true)
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::initial(140.0))
            .column(Column::remainder().at_least(200.0).clip(true))
            .column(Column::initial(70.0))
            .column(Column::initial(90.0))
            .column(Column::initial(170.0))
            .header(24.0, |mut row| {
                for h in ["Date (UTC)", "Program", "Items", "Status", ""] {
                    row.col(|ui| {
                        ui.label(RichText::new(h).strong());
                    });
                }
            })
            .body(|mut body| {
                for m in &self.backups {
                    body.row(28.0, |mut row| {
                        row.col(|ui| {
                            ui.label(format_unix(m.created_unix));
                        });
                        row.col(|ui| {
                            ui.add(egui::Label::new(&m.app_name).truncate())
                                .on_hover_text(&m.id);
                        });
                        row.col(|ui| {
                            ui.label(m.entries.len().to_string());
                        });
                        row.col(|ui| {
                            ui.label(if m.restored { "Restored" } else { "Removed" });
                        });
                        row.col(|ui| {
                            if ui
                                .add_enabled(!m.restored, egui::Button::new("Restore"))
                                .clicked()
                            {
                                actions.push(Action::Restore(m.id.clone()));
                            }
                            if ui.button("Delete").clicked() {
                                actions.push(Action::AskDeleteBackup(m.clone()));
                            }
                        });
                    });
                }
            });
    }

    fn dialog(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if matches!(self.task, Task::None) {
            return;
        }
        let quiet = &mut self.quiet;
        let level = &mut self.level;
        let restore_point = &mut self.restore_point;
        let notes = &self.notes;
        // Esc (or a click beside the dialog) closes dialogs where nothing is
        // running and closing loses nothing.
        let closable = matches!(
            self.task,
            Task::ConfirmUninstall(_)
                | Task::Finished { .. }
                | Task::ForceForm { .. }
                | Task::ConfirmDeleteBackup(_)
                | Task::PickIntro
                | Task::Picked { .. }
                | Task::ConfirmRemoveStartup(_)
                | Task::ConfirmTrash { .. }
                | Task::ConfirmClean { .. }
        );
        let response = egui::Modal::new(egui::Id::unique("task")).show(ctx, |ui| match &mut self.task {
            Task::None => {}
            Task::ConfirmUninstall(apps) => {
                ui.set_width(480.0);
                match apps.as_slice() {
                    [one] => ui.heading(format!("Uninstall {}?", one.name)),
                    many => ui.heading(format!("Uninstall {} programs?", many.len())),
                };
                ui.add_space(6.0);
                if apps.len() > 1 {
                    egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                        for a in apps.iter() {
                            ui.label(format!("•  {}", a.name));
                        }
                    });
                    ui.add_space(4.0);
                    ui.label("Their uninstallers run one after another, then Ferrosweep looks for everything they left behind and shows it all in one list.");
                } else {
                    ui.label("Ferrosweep will run the program's own uninstaller, then look for leftover files, folders and registry entries. You choose what to remove.");
                }
                ui.add_space(8.0);
                ui.checkbox(restore_point, "Create a System Restore point first")
                    .on_hover_text("Lets you roll Windows back if an uninstaller breaks something. Needs administrator rights.");
                ui.checkbox(quiet, "Run uninstallers silently, if the programs support it");
                ui.horizontal(|ui| {
                    ui.label("Leftover scan:");
                    egui::ComboBox::from_id_salt("level_modal").selected_text(level_label(*level)).show_ui(ui, |ui| {
                        for l in [ScanLevel::Quick, ScanLevel::Standard, ScanLevel::Deep] {
                            ui.selectable_value(level, l, level_label(l));
                        }
                    });
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, "Uninstall").clicked() {
                        actions.push(Action::Uninstall(apps.clone()));
                    }
                    if ui.button("Cancel").clicked() {
                        actions.push(Action::CloseTask);
                    }
                });
            }
            Task::RestorePointFailed { apps, error } => {
                ui.set_width(480.0);
                ui.heading("No restore point was created");
                ui.add_space(6.0);
                ui.colored_label(ERROR, error.as_str());
                ui.label("Restore points need administrator rights and System Protection turned on for the system drive (Control Panel > System > System Protection).");
                ui.label("Ferrosweep still backs up every leftover it removes, but it cannot undo what the programs' own uninstallers do.");
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, "Continue without it").clicked() {
                        actions.push(Action::ContinueWithoutRestorePoint(apps.clone()));
                    }
                    if ui.button("Cancel").clicked() {
                        actions.push(Action::CloseTask);
                    }
                });
            }
            Task::Busy { title, detail } => {
                ui.set_width(420.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.heading(title.as_str());
                });
                ui.add_space(4.0);
                ui.label(detail.as_str());
            }
            Task::StillInstalled { done, waiting } => {
                ui.set_width(480.0);
                match waiting.as_slice() {
                    [one] => ui.heading(format!("{} is still installed", one.name)),
                    many => ui.heading(format!("{} programs are still installed", many.len())),
                };
                ui.add_space(6.0);
                if waiting.len() > 1 {
                    for a in waiting.iter() {
                        ui.label(format!("•  {}", a.name));
                    }
                }
                ui.label("If an uninstaller window is still open, finish it there, then click \"Check again\". If you cancelled it, carry on without it.");
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, "Check again").clicked() {
                        actions.push(Action::CheckAgain);
                    }
                    let without = if done.is_empty() { "Stop" } else { "Continue without them" };
                    if ui.button(without).clicked() {
                        actions.push(Action::ContinueWithoutWaiting);
                    }
                    if ui.button("Scan anyway").on_hover_text("Files the programs still use could be removed.").clicked() {
                        actions.push(Action::ScanAnyway);
                    }
                });
            }
            Task::Review { title, items, selected, can_remove, show_owner, .. } => {
                ui.set_width(880.0);
                ui.heading(title.as_str());
                for n in notes.iter() {
                    ui.colored_label(confidence_color(Confidence::Medium), n.as_str());
                }
                if *can_remove {
                    ui.label("Ticked items will be removed (after a backup). Low-confidence items are loose matches: check them before ticking.");
                } else {
                    ui.colored_label(confidence_color(Confidence::Medium), "The program is still installed, so this is a preview only. Uninstall it to remove these.");
                }
                ui.add_space(6.0);
                if *can_remove {
                    ui.horizontal(|ui| {
                        if ui.small_button("Select all").clicked() {
                            selected.iter_mut().for_each(|s| *s = true);
                        }
                        if ui.small_button("Select none").clicked() {
                            selected.iter_mut().for_each(|s| *s = false);
                        }
                        if ui.small_button("Only high confidence").clicked() {
                            for (s, l) in selected.iter_mut().zip(items.iter()) {
                                *s = l.confidence == Confidence::High;
                            }
                        }
                    });
                }
                let can = *can_remove;
                let owner = *show_owner;
                let mut table = TableBuilder::new(ui)
                    .id_salt("leftovers")
                    .striped(true)
                    .cell_layout(Layout::left_to_right(Align::Center))
                    .column(Column::exact(26.0));
                if owner {
                    table = table.column(Column::exact(150.0).clip(true));
                }
                table
                    .column(Column::exact(70.0))
                    .column(Column::exact(70.0))
                    .column(Column::exact(75.0))
                    .column(Column::remainder().clip(true))
                    .max_scroll_height(380.0)
                    .header(22.0, |mut row| {
                        let headers: &[&str] = if owner {
                            &["", "Program", "Match", "Type", "Size", "Location"]
                        } else {
                            &["", "Match", "Type", "Size", "Location"]
                        };
                        for h in headers {
                            row.col(|ui| {
                                ui.label(RichText::new(*h).strong());
                            });
                        }
                    })
                    .body(|body| {
                        body.rows(26.0, items.len(), |mut row| {
                            let i = row.index();
                            let l = &items[i];
                            row.col(|ui| {
                                ui.add_enabled(can, egui::Checkbox::without_text(&mut selected[i]));
                            });
                            if owner {
                                row.col(|ui| {
                                    ui.add(egui::Label::new(l.owner.as_deref().unwrap_or("")).truncate());
                                });
                            }
                            row.col(|ui| {
                                ui.label(RichText::new(l.confidence.to_string()).color(confidence_color(l.confidence)).strong());
                            });
                            row.col(|ui| {
                                ui.label(l.target.kind_label());
                            });
                            row.col(|ui| {
                                ui.label(l.size.map(human_size).unwrap_or_default());
                            });
                            row.col(|ui| {
                                ui.add(egui::Label::new(l.target.to_string()).truncate()).on_hover_text(&l.reason);
                            });
                        });
                    });
                ui.add_space(8.0);
                let count = selected.iter().filter(|s| **s).count();
                let bytes: u64 = items.iter().zip(selected.iter()).filter(|(_, s)| **s).filter_map(|(l, _)| l.size).sum();
                ui.horizontal(|ui| {
                    if can {
                        let label = format!("Remove {count} item(s) ({})", human_size(bytes));
                        if ui.add_enabled(count > 0, egui::Button::new(RichText::new(label).color(Color32::WHITE).strong()).fill(ACCENT)).clicked() {
                            actions.push(Action::Remove);
                        }
                        if ui.button("Keep everything").clicked() {
                            actions.push(Action::CloseTask);
                            actions.push(Action::Refresh);
                        }
                    } else if ui.button("Close").clicked() {
                        actions.push(Action::CloseTask);
                    }
                });
            }
            Task::Finished { title, lines } => {
                ui.set_width(460.0);
                ui.heading(title.as_str());
                ui.add_space(6.0);
                for l in lines.iter() {
                    ui.label(l.as_str());
                }
                ui.add_space(10.0);
                if primary_button(ui, "OK").clicked() {
                    actions.push(Action::CloseTask);
                }
            }
            Task::ForceForm { name, publisher, folder } => {
                ui.set_width(480.0);
                ui.heading("Remove traces of a deleted program");
                ui.label("For programs that are no longer listed, or whose uninstaller is broken. Ferrosweep searches for files, folders and registry entries that match.");
                ui.add_space(8.0);
                egui::Grid::new("force").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                    ui.label("Program name");
                    ui.add(egui::TextEdit::singleline(name).hint_text("e.g. Widgetron").desired_width(300.0));
                    ui.end_row();
                    ui.label("Publisher");
                    ui.add(egui::TextEdit::singleline(publisher).hint_text("optional").desired_width(300.0));
                    ui.end_row();
                    ui.label("Install folder");
                    ui.add(egui::TextEdit::singleline(folder).hint_text(r"optional, e.g. C:\Program Files\Widgetron").desired_width(300.0));
                    ui.end_row();
                    ui.label("Leftover scan");
                    egui::ComboBox::from_id_salt("level_force").selected_text(level_label(*level)).show_ui(ui, |ui| {
                        for l in [ScanLevel::Quick, ScanLevel::Standard, ScanLevel::Deep] {
                            ui.selectable_value(level, l, level_label(l));
                        }
                    });
                    ui.end_row();
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let ok = name.trim().chars().filter(|c| c.is_alphanumeric()).count() >= 2;
                    if ui.add_enabled(ok, egui::Button::new(RichText::new("Scan").color(Color32::WHITE).strong()).fill(ACCENT)).clicked() {
                        actions.push(Action::SubmitForce);
                    }
                    if ui.button("Cancel").clicked() {
                        actions.push(Action::CloseTask);
                    }
                });
            }
            Task::ConfirmRemoveStartup(entry) => {
                ui.set_width(460.0);
                ui.heading(format!("Remove {}?", entry.name));
                ui.add_space(6.0);
                ui.label(format!("It will no longer start with Windows. ({})", entry.location()));
                ui.label(RichText::new(entry.command.as_str()).weak());
                ui.label("The entry is backed up first and can be put back from the Backups page. To keep it but stop it starting, untick it instead.");
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, "Remove").clicked() {
                        actions.push(Action::RemoveStartup(entry.clone()));
                    }
                    if ui.button("Cancel").clicked() {
                        actions.push(Action::CloseTask);
                    }
                });
            }
            Task::ConfirmTrash { path, full, size } => {
                ui.set_width(480.0);
                ui.heading("Move to the Recycle Bin?");
                ui.add_space(6.0);
                ui.label(RichText::new(full.display().to_string()).strong());
                ui.label(format!("{} will go to the Recycle Bin, where you can still get it back.", human_size(*size)));
                ui.label("Only delete things you recognise: programs should be removed with Uninstall instead.");
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, "Move to Recycle Bin").clicked() {
                        actions.push(Action::Trash(path.clone()));
                    }
                    if ui.button("Cancel").clicked() {
                        actions.push(Action::CloseTask);
                    }
                });
            }
            Task::ConfirmClean { ids, bytes } => {
                ui.set_width(460.0);
                ui.heading(format!("Free {}?", human_size(*bytes)));
                ui.add_space(6.0);
                ui.label("The selected temporary files and caches are deleted for good. Windows and programs recreate what they need.");
                if ids.iter().any(|i| i == "recycle-bin") {
                    ui.colored_label(ERROR, "The Recycle Bin is included: files in it cannot be brought back afterwards.");
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, "Clean").clicked() {
                        actions.push(Action::Clean(ids.clone()));
                    }
                    if ui.button("Cancel").clicked() {
                        actions.push(Action::CloseTask);
                    }
                });
            }
            Task::PickIntro => {
                ui.set_width(460.0);
                ui.heading("Pick a program by its window");
                ui.add_space(6.0);
                ui.label("Click Start, then click any window of the program you want to remove. Ferrosweep gets out of the way until you click, then finds which installed program that window belongs to.");
                ui.label("Press Esc to cancel.");
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, "Start").clicked() {
                        actions.push(Action::StartPick);
                    }
                    if ui.button("Cancel").clicked() {
                        actions.push(Action::CloseTask);
                    }
                });
            }
            Task::Picked { app, exe } => {
                ui.set_width(480.0);
                ui.heading(app.name.as_str());
                ui.label(RichText::new(format!("That window belongs to {}", exe.display())).weak());
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, "Uninstall…").clicked() {
                        actions.push(Action::AskUninstall(vec![(**app).clone()]));
                    }
                    if ui.button("Forced uninstall").clicked() {
                        actions.push(Action::Forced((**app).clone()));
                    }
                    if ui.button("Scan leftovers only").clicked() {
                        actions.push(Action::ScanOnly((**app).clone()));
                    }
                    if ui.button("Cancel").clicked() {
                        actions.push(Action::CloseTask);
                    }
                });
            }
            Task::ConfirmDeleteBackup(m) => {
                ui.set_width(420.0);
                ui.heading("Delete this backup?");
                ui.label(format!("The backup of {} ({} item(s)) will be gone for good, and that cleanup can no longer be undone.", m.app_name, m.entries.len()));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if primary_button(ui, "Delete").clicked() {
                        actions.push(Action::DeleteBackup(m.id.clone()));
                    }
                    if ui.button("Cancel").clicked() {
                        actions.push(Action::CloseTask);
                    }
                });
            }
        });
        if closable && response.should_close() {
            actions.push(Action::CloseTask);
        }
    }
}

/// Draw `node`'s children into `area`, recursing into folders while they
/// are big enough. `hovered` collects the chain of items under the pointer.
fn draw_treemap<'a>(
    painter: &egui::Painter,
    node: &'a disk::Node,
    area: egui::Rect,
    depth: u8,
    pointer: Option<egui::Pos2>,
    hovered: &mut Vec<&'a disk::Node>,
) {
    let sizes: Vec<u64> = node.children.iter().map(|c| c.size).collect();
    let layout = disk::Rect {
        x: area.min.x,
        y: area.min.y,
        w: area.width(),
        h: area.height(),
    };
    let text = Color32::from_gray(245);
    for (child, r) in node.children.iter().zip(disk::squarify(&sizes, layout)) {
        let r = egui::Rect::from_min_size(egui::pos2(r.x, r.y), egui::vec2(r.w, r.h))
            .shrink(if depth == 0 { 1.0 } else { 0.5 });
        if r.width() < 1.0 || r.height() < 1.0 {
            continue;
        }
        painter.rect_filled(r, 2.0, node_color(child, depth));
        if depth > 0 {
            painter.rect_stroke(
                r,
                1.0,
                egui::Stroke::new(1.0, Color32::from_black_alpha(80)),
                egui::StrokeKind::Inside,
            );
        }
        let under = pointer.is_some_and(|p| r.contains(p));
        if under {
            hovered.push(child);
        }
        let titled = r.width() > 50.0 && r.height() > 16.0;
        if titled {
            let label = if depth == 0 {
                format!("{}  {}", child.name, human_size(child.size))
            } else {
                child.name.clone()
            };
            let font = egui::FontId::proportional(if depth == 0 { 12.0 } else { 11.0 });
            painter.with_clip_rect(r).text(
                r.min + egui::vec2(4.0, 2.0),
                egui::Align2::LEFT_TOP,
                label,
                font,
                text,
            );
        }
        let room = r.width() > 40.0 && r.height() > 36.0;
        if child.kind == disk::Kind::Folder && !child.children.is_empty() && depth < 2 && room {
            let top = if titled { 16.0 } else { 2.0 };
            let body = egui::Rect::from_min_max(
                r.min + egui::vec2(2.0, top),
                r.max - egui::vec2(2.0, 2.0),
            );
            draw_treemap(
                painter,
                child,
                body,
                depth + 1,
                if under { pointer } else { None },
                hovered,
            );
        }
        if under && depth == 0 {
            painter.rect_stroke(
                r,
                2.0,
                egui::Stroke::new(2.0, Color32::WHITE),
                egui::StrokeKind::Inside,
            );
        }
    }
}

fn filter_label(f: ListFilter) -> &'static str {
    match f {
        ListFilter::All => "All programs",
        ListFilter::Desktop => "Desktop programs",
        ListFilter::Store => "Store apps",
    }
}

fn theme_preference(t: Theme) -> egui::ThemePreference {
    match t {
        Theme::System => egui::ThemePreference::System,
        Theme::Light => egui::ThemePreference::Light,
        Theme::Dark => egui::ThemePreference::Dark,
    }
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A program's icon, or (without one) its first letter on a coloured tile.
fn app_badge(ui: &mut egui::Ui, icon: Option<&egui::TextureHandle>, name: &str, size: f32) {
    if let Some(tex) = icon {
        ui.add(egui::Image::new((tex.id(), egui::vec2(size, size))));
        return;
    }
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let h = name
        .bytes()
        .fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    let colors = [
        Color32::from_rgb(0x5B, 0x6E, 0x8C),
        Color32::from_rgb(0x6A, 0x5A, 0x8E),
        Color32::from_rgb(0x4E, 0x7D, 0x6B),
        Color32::from_rgb(0x8C, 0x6A, 0x4E),
    ];
    ui.painter()
        .rect_filled(rect, size * 0.22, colors[(h % 4) as usize]);
    let letter = name
        .chars()
        .find(|c| c.is_alphanumeric())
        .unwrap_or('?')
        .to_uppercase()
        .to_string();
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        letter,
        egui::FontId::proportional(size * 0.6),
        Color32::WHITE,
    );
}

/// Treemap colours: folders in muted blues, files by type, so big videos,
/// disk images or games stand out.
fn node_color(n: &disk::Node, depth: u8) -> Color32 {
    let base = match n.kind {
        disk::Kind::Folder => Color32::from_rgb(0x4A, 0x5D, 0x7A),
        disk::Kind::Grouped => Color32::from_rgb(0x5B, 0x60, 0x68),
        disk::Kind::Unreadable => Color32::from_rgb(0x44, 0x44, 0x48),
        disk::Kind::File => match n.extension().as_deref() {
            Some("mp4" | "mkv" | "mov" | "avi" | "wmv" | "webm") => {
                Color32::from_rgb(0x8E, 0x5B, 0xB8)
            }
            Some(
                "jpg" | "jpeg" | "png" | "gif" | "bmp" | "tif" | "tiff" | "raw" | "heic" | "webp",
            ) => Color32::from_rgb(0x3F, 0x9A, 0x6A),
            Some("mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac") => {
                Color32::from_rgb(0x2F, 0x9C, 0xA8)
            }
            Some("zip" | "7z" | "rar" | "iso" | "cab" | "msi" | "gz" | "tar" | "pak") => {
                Color32::from_rgb(0xD9, 0x8A, 0x2C)
            }
            Some("exe" | "dll" | "sys") => Color32::from_rgb(0xC0, 0x4F, 0x45),
            Some("pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt") => {
                Color32::from_rgb(0x3B, 0x7D, 0xC4)
            }
            Some("db" | "sqlite" | "log" | "tmp" | "dat") => Color32::from_rgb(0x9A, 0x8C, 0x3A),
            _ => Color32::from_rgb(0x6E, 0x74, 0x7E),
        },
    };
    // Deeper levels a little lighter, so nesting is visible.
    base.lerp_to_gamma(Color32::WHITE, 0.10 * f32::from(depth))
}

fn open_folder(path: &std::path::Path) {
    let opener = if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(opener).arg(path).spawn();
}

impl eframe::App for FerroApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        while let Ok(msg) = self.rx.try_recv() {
            self.handle(&ctx, msg);
        }
        let mut actions = Vec::new();
        if self.disk_progress.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
        }

        egui::Panel::top("top").show(ui, |ui| self.top_bar(ui, &mut actions));
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(if self.status.is_empty() {
                        "Ready"
                    } else {
                        &self.status
                    })
                    .weak(),
                );
            });
        });
        if self.page == Page::Programs {
            egui::Panel::right("details")
                .resizable(true)
                .default_size(330.0)
                .size_range(260.0..=520.0)
                .show(ui, |ui| self.details_panel(ui, &mut actions));
        }
        egui::CentralPanel::default_margins().show(ui, |ui| match self.page {
            Page::Programs => self.programs_page(ui, &mut actions),
            Page::Startup => self.startup_page(ui, &mut actions),
            Page::Disk => self.disk_page(ui, &mut actions),
            Page::Backups => self.backups_page(ui, &mut actions),
            Page::Settings => self.settings_page(ui, &mut actions),
            Page::Tweaks => self.tweaks_page(ui, &mut actions),
        });
        self.dialog(&ctx, &mut actions);
        self.shortcuts(&ctx, &mut actions);
        for a in actions {
            self.apply(&ctx, a);
        }
        // Remember settings as they change.
        let now = self.current_settings();
        if now != self.saved {
            if now.theme != self.saved.theme {
                ctx.set_theme(theme_preference(now.theme));
            }
            if !self.backend.is_demo() {
                if let Err(e) = now.save() {
                    self.status = format!("Could not save the settings: {e:#}");
                }
            }
            self.saved = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(format_unix(0), "1970-01-01 00:00");
        assert_eq!(format_unix(1_765_630_000), "2025-12-13 12:46");
        assert_eq!(format_install_date("20240115"), "2024-01-15");
        assert_eq!(format_install_date("1/15/2024"), "1/15/2024");
    }
}
