//! The Ferrosweep window: program list, details, the uninstall flow and
//! the backups page. Slow work runs on background threads and reports back
//! through a channel.

use crate::backend::{Backend, UninstallOutcome};
use eframe::egui::{self, Align, Color32, Layout, RichText, Sense};
use egui_extras::{Column, TableBuilder};
use ferrosweep::backup::{Manifest, Report};
use ferrosweep::model::{Confidence, Hive, InstalledApp, Leftover, RestorePoint, ScanLevel};
use ferrosweep::ops::{find_app_for_exe, human_size};
use ferrosweep::startup;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

const ACCENT: Color32 = Color32::from_rgb(0xD9, 0x6C, 0x2C);
const ERROR: Color32 = Color32::from_rgb(0xD0, 0x45, 0x45);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Programs,
    Startup,
    Backups,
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
            show_system: false,
            sort: (SortBy::Name, true),
            selected: None,
            checked: BTreeSet::new(),
            level: ScanLevel::Standard,
            quiet: false,
            restore_point: true,
            task: Task::None,
            notes: Vec::new(),
            backups: Vec::new(),
            backups_error: None,
            status: String::new(),
            elevated,
            logo: eframe::icon_data::from_png_bytes(crate::ICON_PNG)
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
            }
            Msg::StartupChanged(r) => {
                match r {
                    Ok(text) => self.status = text,
                    Err(e) => self.finish("Could not change the start-up entry", vec![e]),
                }
                self.load_startup(ctx);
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
            Action::AskUninstall(apps) => {
                // Several programs: silent uninstallers save a lot of clicking.
                if apps.len() > 1 {
                    self.quiet = true;
                }
                self.task = Task::ConfirmUninstall(apps)
            }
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
                if crate::restart_elevated() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                } else {
                    self.status = "Could not restart as administrator.".into();
                }
            }
            Action::OpenPick => self.task = Task::PickIntro,
            Action::LoadStartup => self.load_startup(ctx),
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
                (Page::Backups, "Backups"),
            ] {
                if ui.selectable_label(self.page == page, RichText::new(label).size(15.0)).clicked() {
                    self.page = page;
                    if page == Page::Backups {
                        actions.push(Action::LoadBackups);
                    }
                    if page == Page::Startup {
                        actions.push(Action::LoadStartup);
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
        ui.label(RichText::new(&app.name).size(18.0).strong());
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
                    if app.is_msi {
                        "Windows Installer (MSI)".into()
                    } else {
                        "Own uninstaller".into()
                    },
                );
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
            ui.add(
                egui::TextEdit::singleline(&mut self.filter)
                    .hint_text("Search programs or publishers")
                    .desired_width(230.0),
            );
            ui.checkbox(&mut self.show_system, "Show system components");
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
                return;
            }
            if primary_button(ui, &format!("Uninstall {} ticked", picked.len())).clicked() {
                actions.push(Action::AskUninstall(picked.clone()));
            }
            if ui.button("Untick all").clicked() {
                actions.push(Action::SetChecked(
                    picked.iter().map(app_key).collect(),
                    false,
                ));
            }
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
            Page::Backups => self.backups_page(ui, &mut actions),
        });
        self.dialog(&ctx, &mut actions);
        for a in actions {
            self.apply(&ctx, a);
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
