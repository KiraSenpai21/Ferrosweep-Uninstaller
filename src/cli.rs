//! Ferrosweep command-line interface: what runs when `ferrosweep` is
//! given a command.

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use ferrosweep::matcher::AppMatcher;
use ferrosweep::model::{Confidence, Hive, InstalledApp, Leftover, RestorePoint, ScanLevel};
use ferrosweep::ops::{find_leftovers, find_leftovers_many, human_size, installed_apps};
use ferrosweep::{backup, cleaner, cmdline, disk, leftovers, platform, startup, tweaks};
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(
    name = "ferrosweep",
    version,
    about = "Uninstall programs and sweep away the files and registry entries they leave behind"
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List installed programs.
    List {
        /// Only programs whose name or publisher contains this text.
        filter: Option<String>,
        /// Include system components and updates.
        #[arg(long)]
        all: bool,
        /// Print JSON instead of a table.
        #[arg(long)]
        json: bool,
        /// Print CSV (for a spreadsheet) instead of a table.
        #[arg(long, conflicts_with = "json")]
        csv: bool,
    },
    /// Show everything known about one program.
    Info { app: String },
    /// Run programs' uninstallers, then remove their leftovers. Name
    /// several programs to remove them in one go.
    Uninstall {
        /// Program names (or parts of them) or registry ids.
        #[arg(required = true, num_args = 1..)]
        apps: Vec<String>,
        #[command(flatten)]
        opts: CleanOpts,
        #[command(flatten)]
        run: RunOpts,
        /// Skip the programs' own uninstallers and only remove leftovers.
        #[arg(long)]
        skip_uninstaller: bool,
    },
    /// Pick the program to uninstall by clicking one of its windows.
    Pick {
        #[command(flatten)]
        opts: CleanOpts,
        #[command(flatten)]
        run: RunOpts,
    },
    /// Look for a program's files and registry entries without changing anything.
    Scan {
        app: String,
        #[arg(long, value_enum, default_value_t = ScanLevel::Standard)]
        level: ScanLevel,
        #[arg(long)]
        json: bool,
    },
    /// Remove the traces of a program that is already gone or whose uninstaller is broken.
    Force {
        /// Program name.
        name: String,
        /// Publisher, to also find the publisher's folders and keys.
        #[arg(long)]
        publisher: Option<String>,
        /// Folder the program was installed in.
        #[arg(long)]
        path: Option<PathBuf>,
        #[command(flatten)]
        opts: CleanOpts,
    },
    /// Show and control what starts with Windows.
    Startup {
        #[command(subcommand)]
        action: Option<StartupCmd>,
    },
    /// Windows settings that make a PC quicker or more private, each
    /// undoable.
    Tweaks {
        #[command(subcommand)]
        action: Option<TweaksCmd>,
    },
    /// Show what takes up space on a drive or in a folder.
    Disk {
        /// Folder or drive to scan (default: the system drive).
        path: Option<PathBuf>,
        /// How many levels of folders to show.
        #[arg(long, default_value_t = 1)]
        depth: usize,
        /// How many items to show per folder.
        #[arg(long, default_value_t = 15)]
        top: usize,
    },
    /// Delete temporary files, caches and other junk.
    Clean {
        /// Categories to clean, by id (default: the recommended ones).
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
        /// Clean every category, including browser caches and the Recycle Bin.
        #[arg(long)]
        all: bool,
        /// Only show what would be freed.
        #[arg(long)]
        dry_run: bool,
        /// Do not ask.
        #[arg(short, long)]
        yes: bool,
    },
    /// List backups of removed leftovers.
    Backups,
    /// Put back everything removed in one backup.
    Restore { id: String },
    /// Delete a backup permanently.
    DeleteBackup { id: String },
}

#[derive(Subcommand)]
enum StartupCmd {
    /// List everything that starts with Windows (the default).
    List {
        #[arg(long)]
        json: bool,
    },
    /// Stop an entry from starting with Windows, without deleting it.
    Disable { name: String },
    /// Let a switched-off entry start with Windows again.
    Enable { name: String },
    /// Delete an entry (after backing it up).
    Remove {
        name: String,
        #[arg(short, long)]
        yes: bool,
    },
    /// Show entries that usually don't need to start with Windows.
    Recommend,
    /// Switch off every recommended entry (undo with `startup revert`).
    ApplyRecommended,
    /// Turn back on what `apply-recommended` switched off.
    Revert,
}

#[derive(Subcommand)]
enum TweaksCmd {
    /// List the tweaks and whether each is applied (the default).
    List,
    /// Apply a tweak, saving the settings it changes first.
    Apply { id: String },
    /// Put back the settings a tweak changed.
    Undo { id: String },
    /// Undo every tweak applied with Ferrosweep.
    UndoAll,
}

#[derive(clap::Args)]
struct RunOpts {
    /// Run uninstallers silently when the program supports it.
    #[arg(long)]
    quiet: bool,
    /// Do not create a System Restore point before uninstalling.
    #[arg(long)]
    no_restore_point: bool,
}

#[derive(clap::Args)]
struct CleanOpts {
    /// How hard to look for leftovers.
    #[arg(long, value_enum, default_value_t = ScanLevel::Standard)]
    level: ScanLevel,
    /// Do not ask: remove every high and medium confidence leftover.
    #[arg(short, long)]
    yes: bool,
    /// Show what would be removed, change nothing.
    #[arg(long)]
    dry_run: bool,
}

pub fn main() {
    if let Err(e) = run(Cli::parse()) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Cmd::List {
            filter,
            all,
            json,
            csv,
        } => cmd_list(filter, all, json, csv),
        Cmd::Info { app } => cmd_info(&app),
        Cmd::Uninstall {
            apps,
            opts,
            run,
            skip_uninstaller,
        } => {
            let apps = apps
                .iter()
                .map(|q| resolve(q))
                .collect::<Result<Vec<_>>>()?;
            cmd_uninstall(apps, &opts, &run, skip_uninstaller)
        }
        Cmd::Pick { opts, run } => cmd_pick(&opts, &run),
        Cmd::Scan { app, level, json } => cmd_scan(&app, level, json),
        Cmd::Force {
            name,
            publisher,
            path,
            opts,
        } => cmd_force(&name, publisher.as_deref(), path, &opts),
        Cmd::Startup { action } => cmd_startup(action.unwrap_or(StartupCmd::List { json: false })),
        Cmd::Tweaks { action } => cmd_tweaks(action.unwrap_or(TweaksCmd::List)),
        Cmd::Disk { path, depth, top } => cmd_disk(path, depth, top),
        Cmd::Clean {
            only,
            all,
            dry_run,
            yes,
        } => cmd_clean(&only, all, dry_run, yes),
        Cmd::Backups => cmd_backups(),
        Cmd::Restore { id } => cmd_restore(&id),
        Cmd::DeleteBackup { id } => {
            backup::delete(&id)?;
            println!("Deleted backup {id}.");
            Ok(())
        }
    }
}

// ---------------------------------------------------------------- helpers

fn truncate(s: &str, width: usize) -> String {
    if s.chars().count() <= width {
        format!("{s:width$}")
    } else {
        let mut t: String = s.chars().take(width.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

fn prompt(question: &str) -> Result<String> {
    print!("{question}");
    io::stdout().flush()?;
    let mut line = String::new();
    if io::stdin().lock().read_line(&mut line)? == 0 {
        bail!("no input (stdin closed); use --yes to run unattended");
    }
    Ok(line.trim().to_string())
}

fn confirm(question: &str) -> Result<bool> {
    let a = prompt(&format!("{question} [y/N] "))?.to_ascii_lowercase();
    Ok(a == "y" || a == "yes")
}

/// Find one program by registry id, exact name or part of the name.
fn resolve(query: &str) -> Result<InstalledApp> {
    let apps = installed_apps(true)?;
    let q = query.to_lowercase();
    let by_id: Vec<_> = apps
        .iter()
        .filter(|a| a.id.eq_ignore_ascii_case(query))
        .collect();
    let by_name: Vec<_> = apps.iter().filter(|a| a.name.to_lowercase() == q).collect();
    let partial: Vec<_> = apps
        .iter()
        .filter(|a| !a.is_system && a.name.to_lowercase().contains(&q))
        .collect();
    let candidates = [by_id, by_name, partial]
        .into_iter()
        .find(|v| !v.is_empty())
        .unwrap_or_default();
    match candidates.as_slice() {
        [] => bail!("no installed program matches {query:?} (try `ferrosweep list`)"),
        [one] => Ok((*one).clone()),
        many => {
            let mut msg = format!(
                "{query:?} matches {} programs; use the name or the id:\n",
                many.len()
            );
            for a in many {
                msg.push_str(&format!("  {}  [id: {}]\n", a.name, a.id));
            }
            bail!(msg.trim_end().to_string())
        }
    }
}

fn print_leftovers(items: &[Leftover], selected: Option<&[bool]>) {
    for (i, l) in items.iter().enumerate() {
        let mark = match selected {
            Some(sel) if sel[i] => "[x] ",
            Some(_) => "[ ] ",
            None => "",
        };
        let size = l.size.map(human_size).unwrap_or_default();
        println!(
            "{mark}{:>3}. {:<6} {:<9} {:>9}  {}",
            i + 1,
            l.confidence.to_string(),
            l.target.kind_label(),
            size,
            l.target
        );
        let owner = l
            .owner
            .as_deref()
            .map(|o| format!("[{o}] "))
            .unwrap_or_default();
        println!("{}            {owner}{}", " ".repeat(mark.len()), l.reason);
    }
}

/// Parse "1,3-5" into zero-based indexes.
fn parse_selection(input: &str, len: usize) -> Option<Vec<usize>> {
    let mut out = Vec::new();
    for part in input.split([',', ' ']).filter(|p| !p.is_empty()) {
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (
                a.trim().parse::<usize>().ok()?,
                b.trim().parse::<usize>().ok()?,
            ),
            None => {
                let n = part.trim().parse::<usize>().ok()?;
                (n, n)
            }
        };
        if a == 0 || b < a || b > len {
            return None;
        }
        out.extend(a - 1..b);
    }
    Some(out)
}

/// Let the user pick what to remove. Low-confidence items start unselected.
fn choose(items: Vec<Leftover>, yes: bool) -> Result<Vec<Leftover>> {
    let mut selected: Vec<bool> = items
        .iter()
        .map(|l| l.confidence >= Confidence::Medium)
        .collect();
    if yes || !io::stdin().is_terminal() {
        if !yes {
            bail!("not running in a terminal; use --yes to remove without asking");
        }
        print_leftovers(&items, Some(&selected));
    } else {
        loop {
            print_leftovers(&items, Some(&selected));
            println!();
            println!("Low-confidence items are not selected: check them before you add them.");
            let a = prompt("Numbers (e.g. 2,5-7) toggle items, a = all, none = clear, y = remove selected, n = cancel: ")?;
            match a.to_ascii_lowercase().as_str() {
                "y" | "yes" => break,
                "n" | "no" | "q" | "" => return Ok(Vec::new()),
                "a" | "all" => selected.iter_mut().for_each(|s| *s = true),
                "none" => selected.iter_mut().for_each(|s| *s = false),
                other => match parse_selection(other, items.len()) {
                    Some(idx) => idx.into_iter().for_each(|i| selected[i] = !selected[i]),
                    None => println!("Did not understand {other:?}."),
                },
            }
            println!();
        }
    }
    Ok(items
        .into_iter()
        .zip(selected)
        .filter_map(|(l, s)| s.then_some(l))
        .collect())
}

fn clean(app: &InstalledApp, opts: &CleanOpts) -> Result<()> {
    clean_many(std::slice::from_ref(app), opts)
}

/// Name for a backup of several programs' leftovers.
fn batch_name(apps: &[InstalledApp]) -> String {
    match apps {
        [one] => one.name.clone(),
        many => {
            let names: Vec<&str> = many.iter().map(|a| a.name.as_str()).collect();
            format!("{} programs: {}", many.len(), names.join(", "))
        }
    }
}

fn clean_many(apps: &[InstalledApp], opts: &CleanOpts) -> Result<()> {
    if apps.is_empty() {
        return Ok(());
    }
    println!("Scanning for leftovers ({:?} scan)…", opts.level);
    let start = Instant::now();
    let found = find_leftovers_many(apps, opts.level);
    println!("Scan took {:.2?}.", start.elapsed());
    if found.is_empty() {
        println!("No leftovers found. All clean.");
        return Ok(());
    }
    println!("Found {} leftover item(s):\n", found.len());
    if opts.dry_run {
        print_leftovers(&found, None);
        println!("\nDry run: nothing was changed.");
        return Ok(());
    }
    let chosen = choose(found, opts.yes)?;
    if chosen.is_empty() {
        println!("Nothing removed.");
        return Ok(());
    }
    let report = backup::remove(&batch_name(apps), &chosen)?;
    println!("\nRemoved {} item(s).", report.removed);
    for (what, why) in &report.failed {
        println!("  could not remove {what}: {why}");
    }
    if let Some(id) = report.backup_id {
        println!("A backup was kept. To undo: ferrosweep restore {id}");
    }
    Ok(())
}

// ---------------------------------------------------------------- commands

fn cmd_list(filter: Option<String>, all: bool, json: bool, csv: bool) -> Result<()> {
    let mut apps = installed_apps(all)?;
    if let Some(f) = filter {
        let f = f.to_lowercase();
        apps.retain(|a| {
            a.name.to_lowercase().contains(&f)
                || a.publisher
                    .as_deref()
                    .is_some_and(|p| p.to_lowercase().contains(&f))
        });
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&apps)?);
        return Ok(());
    }
    if csv {
        print!("{}", ferrosweep::ops::programs_csv(&apps));
        return Ok(());
    }
    println!(
        "{} {} {} {:>9}",
        truncate("Name", 44),
        truncate("Version", 16),
        truncate("Publisher", 26),
        "Size"
    );
    println!("{}", "-".repeat(98));
    for a in &apps {
        println!(
            "{} {} {} {:>9}",
            truncate(&a.name, 44),
            truncate(a.version.as_deref().unwrap_or(""), 16),
            truncate(a.publisher.as_deref().unwrap_or(""), 26),
            a.estimated_size_kb
                .map(|k| human_size(k * 1024))
                .unwrap_or_default()
        );
    }
    println!("\n{} program(s).", apps.len());
    Ok(())
}

fn cmd_info(query: &str) -> Result<()> {
    let app = resolve(query)?;
    let opt = |v: &Option<String>| v.clone().unwrap_or_else(|| "-".into());
    println!("Name:             {}", app.name);
    println!("Version:          {}", opt(&app.version));
    println!("Publisher:        {}", opt(&app.publisher));
    println!("Id:               {}", app.id);
    let m = AppMatcher::new(&app);
    match (&app.install_location, leftovers::install_dir(&app, &m)) {
        (Some(p), _) => println!("Install folder:   {}", p.display()),
        (None, Some(p)) => println!("Install folder:   {} (guessed)", p.display()),
        (None, None) => println!("Install folder:   -"),
    }
    println!("Installed on:     {}", opt(&app.install_date));
    println!(
        "Size:             {}",
        app.estimated_size_kb
            .map(|k| human_size(k * 1024))
            .unwrap_or("-".into())
    );
    println!(
        "Windows Installer: {}",
        if app.is_msi { "yes" } else { "no" }
    );
    if let Some(pkg) = &app.store {
        println!("Store app:        yes (package {})", pkg.family_name);
    }
    if let Some(k) = &app.registry_key {
        println!("Registry entry:   {k}");
    }
    match platform::app_icon(&app, 32) {
        Some(icon) => {
            let visible = icon.rgba.chunks(4).filter(|p| p[3] > 0).count();
            println!(
                "Icon:             {} x {} pixels, {visible} visible",
                icon.width, icon.height
            );
        }
        None => println!("Icon:             -"),
    }
    println!("Uninstall string: {}", opt(&app.uninstall_string));
    if let Some(c) = cmdline::uninstall_command(&app, false) {
        println!("Will run:         \"{}\" {}", c.program, c.args);
    }
    Ok(())
}

/// Many uninstallers start a copy of themselves and exit right away, so
/// wait a little for the program's entry to disappear.
fn wait_until_gone(app: &InstalledApp, interactive: bool) -> Result<bool> {
    if ferrosweep::ops::wait_until_gone(app, Duration::from_secs(15)) {
        return Ok(true);
    }
    if interactive {
        prompt("If the uninstaller is still open, finish it there, then press Enter here… ")?;
    }
    Ok(!platform::is_still_installed(app))
}

/// Create a System Restore point. Returns false if the user does not want
/// to go on without one.
fn restore_point(apps: &[InstalledApp], interactive: bool) -> Result<bool> {
    println!("Creating a System Restore point (this can take a minute)…");
    let desc = format!("Ferrosweep: before removing {}", batch_name(apps));
    match platform::create_restore_point(&desc) {
        Ok(RestorePoint::Created) => println!("Restore point created."),
        Ok(RestorePoint::Skipped(why)) => {
            println!("Windows did not create a new restore point: {why}");
            println!("(Windows allows one every 24 hours by default; the recent one still protects you.)");
        }
        Err(e) => {
            println!("Could not create a restore point: {e:#}");
            println!("(Restore points need administrator rights and System Protection turned on.)");
            if interactive {
                return confirm("Continue without a restore point?");
            }
            println!(
                "Continuing without one; Ferrosweep still backs up every leftover it removes."
            );
        }
    }
    Ok(true)
}

fn run_uninstaller(
    app: &InstalledApp,
    quiet: bool,
    interactive: bool,
    single: bool,
) -> Result<bool> {
    let Some(c) = cmdline::uninstall_command(app, quiet) else {
        println!(
            "No uninstaller is registered for {}; removing its traces directly.",
            app.name
        );
        return Ok(true);
    };
    println!(
        "Running the uninstaller of {}: \"{}\" {}",
        app.name, c.program, c.args
    );
    let code = platform::run(&c).context("the uninstaller could not be started")?;
    println!(
        "Uninstaller finished (exit code {}).",
        code.map_or("unknown".into(), |c| c.to_string())
    );
    if wait_until_gone(app, interactive)? {
        return Ok(true);
    }
    println!(
        "{} still appears to be installed (the uninstaller may have been cancelled).",
        app.name
    );
    if single && interactive {
        return confirm(
            "Scan for leftovers anyway? Files the program still uses could be removed.",
        );
    }
    println!("Its leftovers will not be removed.");
    Ok(false)
}

fn cmd_uninstall(
    apps: Vec<InstalledApp>,
    opts: &CleanOpts,
    run: &RunOpts,
    skip_uninstaller: bool,
) -> Result<()> {
    let interactive = !opts.yes && io::stdin().is_terminal();
    let single = apps.len() == 1;
    for app in &apps {
        let by = app
            .publisher
            .as_deref()
            .map(|p| format!(" by {p}"))
            .unwrap_or_default();
        println!("{} {}{by}", app.name, app.version.as_deref().unwrap_or(""));
    }
    let machine_wide = apps.iter().any(|a| {
        a.registry_key
            .as_ref()
            .is_some_and(|k| k.hive == Hive::LocalMachine)
    });
    if machine_wide && !platform::is_elevated() {
        println!("Warning: installed for all users. Run Ferrosweep as administrator,");
        println!("or uninstallers may fail and machine-wide leftovers cannot be removed.");
    }
    if opts.dry_run {
        for app in &apps {
            if let Some(c) = cmdline::uninstall_command(app, run.quiet) {
                println!("Would run: \"{}\" {}", c.program, c.args);
            }
        }
        return clean_many(&apps, opts);
    }
    let question = if single {
        format!("Uninstall {}?", apps[0].name)
    } else {
        format!("Uninstall these {} programs?", apps.len())
    };
    if interactive && !confirm(&question)? {
        println!("Cancelled.");
        return Ok(());
    }
    if !skip_uninstaller && !run.no_restore_point && !restore_point(&apps, interactive)? {
        println!("Cancelled.");
        return Ok(());
    }
    let mut done = Vec::new();
    for (n, app) in apps.iter().enumerate() {
        if !single {
            println!("\n[{}/{}] {}", n + 1, apps.len(), app.name);
        }
        if skip_uninstaller {
            done.push(app.clone());
            continue;
        }
        match run_uninstaller(app, run.quiet, interactive, single) {
            Ok(true) => done.push(app.clone()),
            Ok(false) => {}
            Err(e) if single => return Err(e),
            Err(e) => println!("Skipping {}: {e:#}", app.name),
        }
    }
    println!();
    clean_many(&done, opts)
}

fn cmd_pick(opts: &CleanOpts, run: &RunOpts) -> Result<()> {
    println!("Click any window of the program you want to uninstall (Esc cancels)…");
    let Some(exe) = platform::pick_window_program(Duration::from_secs(120))? else {
        println!("Cancelled.");
        return Ok(());
    };
    println!("That window belongs to {}", exe.display());
    let apps = installed_apps(true)?;
    let Some(i) = ferrosweep::ops::find_app_for_exe(&apps, &exe) else {
        bail!(
            "no installed program owns {}. If it was already deleted, use `ferrosweep force`.",
            exe.display()
        );
    };
    cmd_uninstall(vec![apps[i].clone()], opts, run, false)
}

fn cmd_scan(query: &str, level: ScanLevel, json: bool) -> Result<()> {
    let app = resolve(query)?;
    let found = find_leftovers(&app, level);
    if json {
        println!("{}", serde_json::to_string_pretty(&found)?);
    } else if found.is_empty() {
        println!("Nothing found for {}.", app.name);
    } else {
        print_leftovers(&found, None);
        println!("\n{} item(s). Nothing was changed.", found.len());
    }
    Ok(())
}

fn cmd_force(
    name: &str,
    publisher: Option<&str>,
    path: Option<PathBuf>,
    opts: &CleanOpts,
) -> Result<()> {
    // Use the registered entry if there is exactly one (e.g. a broken one),
    // so it gets removed too.
    let mut app = match resolve(name) {
        Ok(a) if a.name.eq_ignore_ascii_case(name) || a.id.eq_ignore_ascii_case(name) => a,
        _ => InstalledApp::manual(name, publisher, None),
    };
    if let Some(p) = publisher {
        app.publisher = Some(p.to_string());
    }
    if let Some(p) = path {
        let p = std::fs::canonicalize(&p).unwrap_or(p);
        app.install_location = Some(p);
    }
    println!("Forced removal of the traces of {}.", app.name);
    clean(&app, opts)
}

fn one_startup_entry(entries: &[startup::Entry], query: &str) -> Result<startup::Entry> {
    match startup::find(entries, query).as_slice() {
        [] => bail!("no start-up entry matches {query:?} (try `ferrosweep startup`)"),
        [one] => Ok((*one).clone()),
        many => {
            let names: Vec<String> = many
                .iter()
                .map(|e| format!("  {} ({})", e.name, e.location()))
                .collect();
            bail!(
                "{query:?} matches several entries; use the full name:\n{}",
                names.join("\n")
            )
        }
    }
}

fn cmd_startup(action: StartupCmd) -> Result<()> {
    let entries = platform::list_startup()?;
    match action {
        StartupCmd::List { json } => {
            if json {
                println!("{}", serde_json::to_string_pretty(&entries)?);
                return Ok(());
            }
            for e in &entries {
                let state = if e.enabled { "on " } else { "off" };
                let missing = if e.missing {
                    "  [program file missing]"
                } else {
                    ""
                };
                println!("{state}  {}  ({}){missing}", e.name, e.location());
                println!("       {}", e.command);
            }
            println!(
                "\n{} entr(ies). Turn one off with `ferrosweep startup disable <NAME>`.",
                entries.len()
            );
        }
        StartupCmd::Disable { name } => {
            let e = one_startup_entry(&entries, &name)?;
            platform::set_startup_enabled(&e, false)?;
            println!("{} will no longer start with Windows.", e.name);
        }
        StartupCmd::Enable { name } => {
            let e = one_startup_entry(&entries, &name)?;
            platform::set_startup_enabled(&e, true)?;
            println!("{} will start with Windows again.", e.name);
        }
        StartupCmd::Recommend => {
            let recs: Vec<_> = entries
                .iter()
                .filter_map(|e| startup::recommendation(e).map(|why| (e, why)))
                .collect();
            if recs.is_empty() {
                println!("Nothing to recommend: everything that starts with Windows looks needed.");
            }
            for (e, why) in &recs {
                println!("{}  ({})\n    {why}", e.name, e.location());
            }
            let pending = startup::load_applied().len();
            if pending > 0 {
                println!("\n{pending} entr(ies) switched off earlier can be turned back on with `ferrosweep startup revert`.");
            }
        }
        StartupCmd::ApplyRecommended => {
            let recs: Vec<startup::Entry> = entries
                .iter()
                .filter(|e| startup::recommendation(e).is_some())
                .cloned()
                .collect();
            let mut done = startup::load_applied();
            let mut count = 0;
            for e in &recs {
                match platform::set_startup_enabled(e, false) {
                    Ok(()) => {
                        println!("Switched off {}.", e.name);
                        done.push(startup::Entry {
                            enabled: false,
                            ..e.clone()
                        });
                        count += 1;
                    }
                    Err(err) => println!("Could not switch off {}: {err:#}", e.name),
                }
            }
            startup::save_applied(&done)?;
            println!("{count} entr(ies) switched off. Undo with `ferrosweep startup revert`.");
        }
        StartupCmd::Revert => {
            let mut left = Vec::new();
            let mut count = 0;
            for e in startup::load_applied() {
                match platform::set_startup_enabled(&e, true) {
                    Ok(()) => {
                        println!("Turned {} back on.", e.name);
                        count += 1;
                    }
                    Err(err) => {
                        println!("Could not turn {} back on: {err:#}", e.name);
                        left.push(e);
                    }
                }
            }
            startup::save_applied(&left)?;
            println!("{count} entr(ies) turned back on.");
        }
        StartupCmd::Remove { name, yes } => {
            let e = one_startup_entry(&entries, &name)?;
            let item = e
                .as_leftover()
                .context("services are not removed here; uninstall their program instead")?;
            if !yes
                && !confirm(&format!(
                    "Remove start-up entry {} ({})?",
                    e.name,
                    e.location()
                ))?
            {
                println!("Cancelled.");
                return Ok(());
            }
            let report = backup::remove(&format!("Start-up entry {}", e.name), &[item])?;
            if let Some((what, why)) = report.failed.first() {
                bail!("could not remove {what}: {why}");
            }
            println!("Removed {}.", e.name);
            if let Some(id) = report.backup_id {
                println!("A backup was kept. To undo: ferrosweep restore {id}");
            }
        }
    }
    Ok(())
}

fn default_scan_root() -> PathBuf {
    match std::env::var_os("SystemDrive") {
        Some(d) => PathBuf::from(format!("{}\\", d.to_string_lossy())),
        None => PathBuf::from("/"),
    }
}

fn print_disk_node(node: &disk::Node, total: u64, depth: usize, top: usize, indent: usize) {
    for child in node.children.iter().take(top) {
        let pct = if total > 0 {
            child.size as f64 * 100.0 / total as f64
        } else {
            0.0
        };
        let bar = "#".repeat((pct / 5.0).round() as usize);
        let mark = match child.kind {
            disk::Kind::Folder => "/",
            disk::Kind::Unreadable => " (no access)",
            _ => "",
        };
        println!(
            "{:>10} {pct:5.1}% {bar:<20} {}{}{mark}",
            human_size(child.size),
            "  ".repeat(indent),
            child.name
        );
        if depth > 1 && child.kind == disk::Kind::Folder {
            print_disk_node(child, total, depth - 1, top, indent + 1);
        }
    }
    if node.children.len() > top {
        println!(
            "{:>10}        {}… {} more",
            "",
            "  ".repeat(indent),
            node.children.len() - top
        );
    }
}

fn cmd_disk(path: Option<PathBuf>, depth: usize, top: usize) -> Result<()> {
    let root = path.unwrap_or_else(default_scan_root);
    println!("Scanning {}…", root.display());
    let start = Instant::now();
    let progress = disk::Progress::default();
    let tree = disk::scan(&root, &progress);
    println!(
        "{} in {} files ({:.1?}).\n",
        human_size(tree.size),
        tree.files,
        start.elapsed()
    );
    print_disk_node(&tree, tree.size, depth.max(1), top.max(1), 0);
    Ok(())
}

fn cmd_clean(only: &[String], all: bool, dry_run: bool, yes: bool) -> Result<()> {
    let cats = cleaner::categories();
    for id in only {
        if !cats.iter().any(|c| c.id == id) {
            let ids: Vec<&str> = cats.iter().map(|c| c.id).collect();
            bail!("unknown category {id:?}; choose from {}", ids.join(", "));
        }
    }
    let chosen = |c: &cleaner::Category| {
        all || (only.is_empty() && c.default_on) || only.iter().any(|o| o == c.id)
    };
    println!("Looking for junk…\n");
    let mut total = 0;
    for c in &cats {
        let found = cleaner::measure(c);
        let pick = chosen(c);
        if pick {
            total += found.bytes;
        }
        println!(
            "[{}] {:<34} {:>10}  {:>7} files   ({})",
            if pick { "x" } else { " " },
            c.name,
            human_size(found.bytes),
            found.files,
            c.id
        );
    }
    println!("\nSelected: {} can be freed.", human_size(total));
    if dry_run || total == 0 {
        if total == 0 {
            println!("Nothing to clean.");
        }
        return Ok(());
    }
    if !yes && !confirm("Delete these files for good?")? {
        println!("Cancelled.");
        return Ok(());
    }
    let mut freed = cleaner::Cleaned::default();
    for c in cats.iter().filter(|c| chosen(c)) {
        let done = cleaner::clean(c);
        freed.bytes += done.bytes;
        freed.files += done.files;
        freed.skipped += done.skipped;
    }
    println!("Freed {} ({} files).", human_size(freed.bytes), freed.files);
    if freed.skipped > 0 {
        println!(
            "{} files were in use or protected and were left alone.",
            freed.skipped
        );
    }
    Ok(())
}

fn cmd_tweaks(action: TweaksCmd) -> Result<()> {
    let sys = tweaks::system().context("tweaks change Windows settings, so they need Windows")?;
    let store = tweaks::default_store();
    match action {
        TweaksCmd::List => {
            for s in tweaks::status(&*sys, &store) {
                let state = match s.state {
                    tweaks::State::Applied if s.undoable => "applied (undoable)",
                    tweaks::State::Applied => "already set",
                    tweaks::State::Partly => "partly applied",
                    tweaks::State::NotApplied => "not applied",
                };
                let admin = if s.tweak.needs_admin {
                    ", needs administrator"
                } else {
                    ""
                };
                println!(
                    "{:<22} {:<20} {} ({}{admin})",
                    s.tweak.id,
                    state,
                    s.tweak.name,
                    s.tweak.category.label()
                );
            }
            println!("\nApply one with `ferrosweep tweaks apply <ID>`; undo with `ferrosweep tweaks undo <ID>`.");
        }
        TweaksCmd::Apply { id } => {
            tweaks::apply(&*sys, &store, &id)?;
            let t = tweaks::catalog().iter().find(|t| t.id == id);
            println!(
                "Applied {}. It takes effect {}. Undo with `ferrosweep tweaks undo {id}`.",
                t.map_or(id.as_str(), |t| t.name),
                t.map_or("at once", |t| t.applies)
            );
        }
        TweaksCmd::Undo { id } => {
            tweaks::undo(&*sys, &store, &id)?;
            println!("Undone: the settings {id} changed are back as they were.");
        }
        TweaksCmd::UndoAll => {
            let ids = tweaks::undo_all(&*sys, &store)?;
            if ids.is_empty() {
                println!("No tweaks to undo.");
            } else {
                println!("Undone: {}.", ids.join(", "));
            }
        }
    }
    Ok(())
}

fn cmd_backups() -> Result<()> {
    let list = backup::list()?;
    if list.is_empty() {
        println!(
            "No backups (they are kept in {}).",
            backup::backup_root().display()
        );
        return Ok(());
    }
    for m in list {
        let state = if m.restored { " (restored)" } else { "" };
        println!(
            "{}  {}: {} item(s){state}",
            m.id,
            m.app_name,
            m.entries.len()
        );
    }
    Ok(())
}

fn cmd_restore(id: &str) -> Result<()> {
    let errors = backup::restore(id)?;
    if errors.is_empty() {
        println!("Restored everything from {id}.");
    } else {
        println!("Restored {id}, with problems:");
        for e in errors {
            println!("  {e}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_parsing() {
        assert_eq!(parse_selection("1,3-5", 5), Some(vec![0, 2, 3, 4]));
        assert_eq!(parse_selection("2 4", 5), Some(vec![1, 3]));
        assert_eq!(parse_selection("0", 5), None);
        assert_eq!(parse_selection("6", 5), None);
        assert_eq!(parse_selection("4-2", 5), None);
        assert_eq!(parse_selection("x", 5), None);
    }
}
