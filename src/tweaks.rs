//! Tweaks: a small catalog of well-known Windows settings that make a PC
//! faster, quieter or more private. Every tweak is revertible: before one is
//! applied, the exact previous values are saved, and undoing it puts them
//! back (deleting values that did not exist before).
//!
//! The system is reached through the [`System`] trait, so all of the logic
//! here is tested without Windows.

use crate::model::Hive;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// A registry value as tweaks read and write it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RegData {
    Dword(u32),
    Sz(String),
}

/// What tweaks need from the system.
pub trait System {
    /// `None` when the value (or its key) does not exist.
    fn read(&self, hive: Hive, key: &str, value: &str) -> Option<RegData>;
    /// Creates the key if needed.
    fn write(&self, hive: Hive, key: &str, value: &str, data: &RegData) -> Result<()>;
    /// Succeeds if the value is already missing.
    fn delete(&self, hive: Hive, key: &str, value: &str) -> Result<()>;
    /// The active power plan's GUID.
    fn active_power_scheme(&self) -> Option<String>;
    fn set_power_scheme(&self, guid: &str) -> Result<()>;
    /// Tell Windows settings changed (optional).
    fn notify_settings_changed(&self) {}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    Performance,
    Privacy,
    Explorer,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::Performance => "Performance",
            Category::Privacy => "Privacy",
            Category::Explorer => "Explorer",
        }
    }
}

/// The value a tweak wants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Desired {
    Dword(u32),
    Sz(&'static str),
}

impl Desired {
    fn data(self) -> RegData {
        match self {
            Desired::Dword(v) => RegData::Dword(v),
            Desired::Sz(s) => RegData::Sz(s.to_string()),
        }
    }
}

/// One registry value a tweak sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Setting {
    pub hive: Hive,
    pub key: &'static str,
    pub value: &'static str,
    pub data: Desired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Registry(&'static [Setting]),
    /// Switch to the power plan with this GUID.
    PowerPlan(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tweak {
    pub id: &'static str,
    pub name: &'static str,
    /// What it does and what it costs, in plain words.
    pub description: &'static str,
    pub category: Category,
    pub needs_admin: bool,
    /// When it takes effect: "at once", "after signing out" or "after a restart".
    pub applies: &'static str,
    pub action: Action,
}

const fn cu(key: &'static str, value: &'static str, data: Desired) -> Setting {
    Setting {
        hive: Hive::CurrentUser,
        key,
        value,
        data,
    }
}

const fn lm(key: &'static str, value: &'static str, data: Desired) -> Setting {
    Setting {
        hive: Hive::LocalMachine,
        key,
        value,
        data,
    }
}

const ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
const CDM: &str = r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager";
/// Windows' built-in High performance plan.
pub const HIGH_PERFORMANCE: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";

static CATALOG: &[Tweak] = &[
    // ------------------------------------------------------------ performance
    Tweak {
        id: "startup-delay",
        name: "No start-up delay for start-up apps",
        description: "Windows waits a few seconds after you sign in before starting the programs in your start-up list. This removes the wait, so they start at once. On a slow disk, sign-in can feel busier for a moment.",
        category: Category::Performance,
        needs_admin: false,
        applies: "after signing out",
        action: Action::Registry(&[cu(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Serialize", "StartupDelayInMSec", Desired::Dword(0))]),
    },
    Tweak {
        id: "menu-delay",
        name: "Faster menus",
        description: "Menus and submenus open after 0.1 seconds instead of 0.4. Nothing is lost; menus may open when you only pass over them.",
        category: Category::Performance,
        needs_admin: false,
        applies: "after signing out",
        action: Action::Registry(&[cu(r"Control Panel\Desktop", "MenuShowDelay", Desired::Sz("100"))]),
    },
    Tweak {
        id: "background-apps",
        name: "Stop Store apps running in the background",
        description: "Microsoft Store apps can no longer run in the background, which saves memory, processor time and battery. Their notifications and live updates (mail, calendar, weather tiles) may arrive only while the app is open.",
        category: Category::Performance,
        needs_admin: false,
        applies: "at once",
        action: Action::Registry(&[cu(r"Software\Microsoft\Windows\CurrentVersion\BackgroundAccessApplications", "GlobalUserDisabled", Desired::Dword(1))]),
    },
    Tweak {
        id: "game-dvr",
        name: "Turn off Game Bar background recording",
        description: "Stops the Xbox Game Bar from recording gameplay in the background, which can cost frame rate in games. You can no longer save clips of what just happened.",
        category: Category::Performance,
        needs_admin: false,
        applies: "at once",
        action: Action::Registry(&[
            cu(r"System\GameConfigStore", "GameDVR_Enabled", Desired::Dword(0)),
            cu(r"Software\Microsoft\Windows\CurrentVersion\GameDVR", "AppCaptureEnabled", Desired::Dword(0)),
        ]),
    },
    Tweak {
        id: "transparency",
        name: "Turn off transparency effects",
        description: "The taskbar, Start menu and windows use solid colours instead of see-through glass, which is a little lighter on older graphics. It looks plainer.",
        category: Category::Performance,
        needs_admin: false,
        applies: "at once",
        action: Action::Registry(&[cu(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "EnableTransparency", Desired::Dword(0))]),
    },
    Tweak {
        id: "visual-effects",
        name: "Visual effects for best performance",
        description: "Turns off animations, shadows and smooth fading (the \"Adjust for best performance\" choice in System Properties). Windows feels snappier on slow PCs but looks plainer, and fonts may look less smooth.",
        category: Category::Performance,
        needs_admin: false,
        applies: "after signing out",
        action: Action::Registry(&[cu(r"Software\Microsoft\Windows\CurrentVersion\Explorer\VisualEffects", "VisualFXSetting", Desired::Dword(2))]),
    },
    Tweak {
        id: "power-plan",
        name: "High performance power plan",
        description: "Switches to Windows' High performance power plan, so the processor does not slow down to save power. Uses more electricity and, on laptops, more battery. Some PCs don't offer this plan.",
        category: Category::Performance,
        needs_admin: false,
        applies: "at once",
        action: Action::PowerPlan(HIGH_PERFORMANCE),
    },
    // ---------------------------------------------------------------- privacy
    Tweak {
        id: "advertising-id",
        name: "Turn off the advertising ID",
        description: "Apps can no longer use your advertising ID to show ads based on what you do across apps. You still see ads, just less personalised ones.",
        category: Category::Privacy,
        needs_admin: false,
        applies: "at once",
        action: Action::Registry(&[cu(r"Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo", "Enabled", Desired::Dword(0))]),
    },
    Tweak {
        id: "tailored-experiences",
        name: "Turn off tailored experiences",
        description: "Microsoft no longer uses your diagnostic data to show you personalised tips, ads and recommendations.",
        category: Category::Privacy,
        needs_admin: false,
        applies: "at once",
        action: Action::Registry(&[cu(r"Software\Microsoft\Windows\CurrentVersion\Privacy", "TailoredExperiencesWithDiagnosticDataEnabled", Desired::Dword(0))]),
    },
    Tweak {
        id: "suggestions",
        name: "No suggestions or auto-installed apps",
        description: "Stops suggested apps and tips in Start and on the lock screen, and stops Windows installing suggested apps by itself. Apps already installed stay.",
        category: Category::Privacy,
        needs_admin: false,
        applies: "at once",
        action: Action::Registry(&[
            cu(CDM, "SubscribedContent-338388Enabled", Desired::Dword(0)),
            cu(CDM, "SubscribedContent-338389Enabled", Desired::Dword(0)),
            cu(CDM, "SystemPaneSuggestionsEnabled", Desired::Dword(0)),
            cu(CDM, "SilentInstalledAppsEnabled", Desired::Dword(0)),
        ]),
    },
    Tweak {
        id: "web-search",
        name: "No web results in Start search",
        description: "Searching from Start only looks on your PC, without sending what you type to Bing. You no longer get web answers in Start.",
        category: Category::Privacy,
        needs_admin: false,
        applies: "after signing out",
        action: Action::Registry(&[
            cu(r"Software\Microsoft\Windows\CurrentVersion\Search", "BingSearchEnabled", Desired::Dword(0)),
            cu(r"Software\Policies\Microsoft\Windows\Explorer", "DisableSearchBoxSuggestions", Desired::Dword(1)),
        ]),
    },
    Tweak {
        id: "telemetry",
        name: "Diagnostic data to the minimum",
        description: "Windows sends Microsoft only the required diagnostic data, not the optional extra. Settings may say \"some settings are managed by your organization\" while this is on.",
        category: Category::Privacy,
        needs_admin: true,
        applies: "after a restart",
        action: Action::Registry(&[lm(r"SOFTWARE\Policies\Microsoft\Windows\DataCollection", "AllowTelemetry", Desired::Dword(1))]),
    },
    Tweak {
        id: "activity-history",
        name: "Turn off activity history",
        description: "Windows stops keeping (and uploading) a history of the apps, files and sites you use. Features that show recent activity across devices stop working.",
        category: Category::Privacy,
        needs_admin: true,
        applies: "at once",
        action: Action::Registry(&[
            lm(r"SOFTWARE\Policies\Microsoft\Windows\System", "PublishUserActivities", Desired::Dword(0)),
            lm(r"SOFTWARE\Policies\Microsoft\Windows\System", "UploadUserActivities", Desired::Dword(0)),
        ]),
    },
    // --------------------------------------------------------------- explorer
    Tweak {
        id: "file-extensions",
        name: "Show file extensions",
        description: "File Explorer shows the end of file names (.exe, .pdf, .jpg). Makes it easier to spot what a file really is, such as a program pretending to be a document.",
        category: Category::Explorer,
        needs_admin: false,
        applies: "at once",
        action: Action::Registry(&[cu(ADVANCED, "HideFileExt", Desired::Dword(0))]),
    },
    Tweak {
        id: "hidden-files",
        name: "Show hidden files",
        description: "File Explorer shows files and folders marked as hidden, such as AppData. Handy when cleaning up; be careful not to delete things you don't recognise.",
        category: Category::Explorer,
        needs_admin: false,
        applies: "at once",
        action: Action::Registry(&[cu(ADVANCED, "Hidden", Desired::Dword(1))]),
    },
    Tweak {
        id: "explorer-this-pc",
        name: "Open File Explorer to This PC",
        description: "File Explorer opens on This PC (your drives) instead of Home or Quick access.",
        category: Category::Explorer,
        needs_admin: false,
        applies: "at once",
        action: Action::Registry(&[cu(ADVANCED, "LaunchTo", Desired::Dword(1))]),
    },
];

/// Every tweak Ferrosweep offers.
pub fn catalog() -> &'static [Tweak] {
    CATALOG
}

fn find(id: &str) -> Result<&'static Tweak> {
    CATALOG.iter().find(|t| t.id == id).with_context(|| {
        let ids: Vec<&str> = CATALOG.iter().map(|t| t.id).collect();
        format!("unknown tweak {id:?}; choose from {}", ids.join(", "))
    })
}

// ------------------------------------------------------------------ state

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Applied,
    NotApplied,
    /// Some of its settings are as the tweak wants, some are not.
    Partly,
}

pub fn state(sys: &dyn System, tweak: &Tweak) -> State {
    match tweak.action {
        Action::PowerPlan(guid) => {
            if sys
                .active_power_scheme()
                .is_some_and(|g| g.eq_ignore_ascii_case(guid))
            {
                State::Applied
            } else {
                State::NotApplied
            }
        }
        Action::Registry(settings) => {
            let set = settings
                .iter()
                .filter(|s| sys.read(s.hive, s.key, s.value).as_ref() == Some(&s.data.data()))
                .count();
            match set {
                0 => State::NotApplied,
                n if n == settings.len() => State::Applied,
                _ => State::Partly,
            }
        }
    }
}

pub struct Status {
    pub tweak: &'static Tweak,
    pub state: State,
    /// Ferrosweep applied it and saved what was there before.
    pub undoable: bool,
}

pub fn status(sys: &dyn System, store: &Path) -> Vec<Status> {
    let records = load(store).unwrap_or_default();
    CATALOG
        .iter()
        .map(|t| Status {
            tweak: t,
            state: state(sys, t),
            undoable: records.applied.iter().any(|r| r.id == t.id),
        })
        .collect()
}

// ------------------------------------------------------------- saved state

/// What was there before Ferrosweep changed one value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviousValue {
    pub hive: Hive,
    pub key: String,
    pub value: String,
    /// `None`: the value did not exist.
    pub data: Option<RegData>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Previous {
    Registry(Vec<PreviousValue>),
    /// The power plan that was active (`None` if it could not be read).
    PowerPlan(Option<String>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub applied_unix: u64,
    pub previous: Previous,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Records {
    pub applied: Vec<Record>,
}

/// Where applied tweaks and their previous values are kept:
/// `FERROSWEEP_TWEAKS_FILE`, otherwise `%APPDATA%\Ferrosweep\tweaks.json`
/// (or `~/.local/share/ferrosweep/tweaks.json`).
pub fn default_store() -> PathBuf {
    if let Some(f) = std::env::var_os("FERROSWEEP_TWEAKS_FILE") {
        return PathBuf::from(f);
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata)
            .join("Ferrosweep")
            .join("tweaks.json");
    }
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("ferrosweep").join("tweaks.json")
}

pub fn load(store: &Path) -> Result<Records> {
    match fs::read(store) {
        Ok(data) => {
            serde_json::from_slice(&data).with_context(|| format!("reading {}", store.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Records::default()),
        Err(e) => Err(e).with_context(|| format!("reading {}", store.display())),
    }
}

fn save(store: &Path, records: &Records) -> Result<()> {
    if let Some(dir) = store.parent() {
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    // Write then rename, so a crash never leaves a half-written file.
    let tmp = store.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(records)?)
        .with_context(|| format!("writing {}", tmp.display()))?;
    fs::rename(&tmp, store).with_context(|| format!("writing {}", store.display()))
}

fn hive_name(h: Hive) -> &'static str {
    match h {
        Hive::CurrentUser => "HKCU",
        Hive::LocalMachine => "HKLM",
    }
}

fn admin_hint(h: Hive) -> &'static str {
    match h {
        Hive::LocalMachine => " (this needs administrator rights)",
        Hive::CurrentUser => "",
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ------------------------------------------------------------ apply / undo

/// Apply a tweak, saving the current values first so it can be undone.
/// Applying an already-recorded tweak again keeps the original record.
pub fn apply(sys: &dyn System, store: &Path, id: &str) -> Result<()> {
    let tweak = find(id)?;
    let mut records = load(store)?;
    if !records.applied.iter().any(|r| r.id == id) {
        let previous = match tweak.action {
            Action::Registry(settings) => Previous::Registry(
                settings
                    .iter()
                    .map(|s| PreviousValue {
                        hive: s.hive,
                        key: s.key.to_string(),
                        value: s.value.to_string(),
                        data: sys.read(s.hive, s.key, s.value),
                    })
                    .collect(),
            ),
            Action::PowerPlan(_) => Previous::PowerPlan(sys.active_power_scheme()),
        };
        // Save before changing anything: a failure halfway is still undoable.
        records.applied.push(Record {
            id: id.to_string(),
            applied_unix: now_unix(),
            previous,
        });
        save(store, &records)?;
    }
    match tweak.action {
        Action::Registry(settings) => {
            for s in settings {
                sys.write(s.hive, s.key, s.value, &s.data.data())
                    .with_context(|| {
                        format!(
                            "setting {}\\{} {}{}",
                            hive_name(s.hive),
                            s.key,
                            s.value,
                            admin_hint(s.hive)
                        )
                    })?;
            }
        }
        Action::PowerPlan(guid) => sys.set_power_scheme(guid).context(
            "switching the power plan (this PC may not offer the High performance plan)",
        )?,
    }
    sys.notify_settings_changed();
    Ok(())
}

/// Put back exactly what was there before the tweak was applied.
pub fn undo(sys: &dyn System, store: &Path, id: &str) -> Result<()> {
    let tweak = find(id)?;
    let mut records = load(store)?;
    let Some(pos) = records.applied.iter().position(|r| r.id == id) else {
        if state(sys, tweak) == State::NotApplied {
            bail!("\"{}\" is not applied", tweak.name);
        }
        bail!(
            "\"{}\" was not applied by Ferrosweep, so there is no saved earlier state to go back to; change it in Windows' own settings instead",
            tweak.name
        );
    };
    match &records.applied[pos].previous {
        Previous::Registry(values) => {
            for v in values {
                let res = match &v.data {
                    Some(data) => sys.write(v.hive, &v.key, &v.value, data),
                    None => sys.delete(v.hive, &v.key, &v.value),
                };
                res.with_context(|| {
                    format!(
                        "restoring {}\\{} {}{}",
                        hive_name(v.hive),
                        v.key,
                        v.value,
                        admin_hint(v.hive)
                    )
                })?;
            }
        }
        Previous::PowerPlan(Some(guid)) => sys
            .set_power_scheme(guid)
            .context("switching back to the earlier power plan")?,
        Previous::PowerPlan(None) => bail!(
            "the earlier power plan is not known; choose one in Control Panel > Power Options"
        ),
    }
    records.applied.remove(pos);
    save(store, &records)?;
    sys.notify_settings_changed();
    Ok(())
}

/// Undo every tweak Ferrosweep applied, newest first. Returns the ids undone.
pub fn undo_all(sys: &dyn System, store: &Path) -> Result<Vec<String>> {
    let ids: Vec<String> = load(store)?
        .applied
        .iter()
        .rev()
        .map(|r| r.id.clone())
        .collect();
    let mut done = Vec::new();
    for id in ids {
        undo(sys, store, &id).with_context(|| format!("undoing {id}"))?;
        done.push(id);
    }
    Ok(done)
}

/// The GUID in `powercfg /getactivescheme` output
/// (`Power Scheme GUID: 381b4222-f694-41f0-9685-ff5bb260df2e  (Balanced)`).
pub fn parse_power_scheme(output: &str) -> Option<String> {
    output
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')')
        .find_map(|word| {
            let w = word.trim();
            let parts: Vec<&str> = w.split('-').collect();
            let lens = [8, 4, 4, 4, 12];
            (parts.len() == 5
                && parts
                    .iter()
                    .zip(lens)
                    .all(|(p, l)| p.len() == l && p.chars().all(|c| c.is_ascii_hexdigit())))
            .then(|| w.to_ascii_lowercase())
        })
}

// ---------------------------------------------------------------- windows

#[cfg(windows)]
mod windows_system {
    use super::{parse_power_scheme, RegData, System};
    use crate::model::Hive;
    use anyhow::{bail, Context, Result};
    use std::os::windows::process::CommandExt;
    use winreg::enums::*;
    use winreg::RegKey;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    pub struct WindowsSystem;

    fn root(h: Hive) -> RegKey {
        RegKey::predef(match h {
            Hive::LocalMachine => HKEY_LOCAL_MACHINE,
            Hive::CurrentUser => HKEY_CURRENT_USER,
        })
    }

    fn powercfg(args: &[&str]) -> Result<String> {
        let out = std::process::Command::new("powercfg.exe")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .context("starting powercfg.exe")?;
        if !out.status.success() {
            bail!(
                "powercfg failed: {}",
                String::from_utf8_lossy(&out.stdout).trim()
            );
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    impl System for WindowsSystem {
        fn read(&self, hive: Hive, key: &str, value: &str) -> Option<RegData> {
            let k = root(hive)
                .open_subkey_with_flags(key, KEY_READ | KEY_WOW64_64KEY)
                .ok()?;
            let raw = k.get_raw_value(value).ok()?;
            match raw.vtype {
                REG_DWORD => k.get_value::<u32, _>(value).ok().map(RegData::Dword),
                REG_SZ | REG_EXPAND_SZ => k.get_value::<String, _>(value).ok().map(RegData::Sz),
                _ => None,
            }
        }

        fn write(&self, hive: Hive, key: &str, value: &str, data: &RegData) -> Result<()> {
            let (k, _) =
                root(hive).create_subkey_with_flags(key, KEY_ALL_ACCESS | KEY_WOW64_64KEY)?;
            match data {
                RegData::Dword(v) => k.set_value(value, v)?,
                RegData::Sz(s) => k.set_value(value, s)?,
            }
            Ok(())
        }

        fn delete(&self, hive: Hive, key: &str, value: &str) -> Result<()> {
            let Ok(k) = root(hive).open_subkey_with_flags(key, KEY_SET_VALUE | KEY_WOW64_64KEY)
            else {
                return Ok(()); // key missing: so is the value
            };
            match k.delete_value(value) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e.into()),
            }
        }

        fn active_power_scheme(&self) -> Option<String> {
            powercfg(&["/getactivescheme"])
                .ok()
                .as_deref()
                .and_then(parse_power_scheme)
        }

        fn set_power_scheme(&self, guid: &str) -> Result<()> {
            powercfg(&["/setactive", guid]).map(|_| ())
        }
    }
}

#[cfg(windows)]
pub use windows_system::WindowsSystem;

/// The real system: Windows only.
pub fn system() -> Option<Box<dyn System>> {
    #[cfg(windows)]
    {
        Some(Box::new(WindowsSystem))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    #[derive(Default)]
    struct FakeSystem {
        values: RefCell<HashMap<(Hive, String, String), RegData>>,
        scheme: RefCell<Option<String>>,
        fail_hklm: bool,
    }

    fn k(hive: Hive, key: &str, value: &str) -> (Hive, String, String) {
        (hive, key.to_lowercase(), value.to_lowercase())
    }

    impl System for FakeSystem {
        fn read(&self, hive: Hive, key: &str, value: &str) -> Option<RegData> {
            self.values.borrow().get(&k(hive, key, value)).cloned()
        }
        fn write(&self, hive: Hive, key: &str, value: &str, data: &RegData) -> Result<()> {
            if self.fail_hklm && hive == Hive::LocalMachine {
                bail!("access denied");
            }
            self.values
                .borrow_mut()
                .insert(k(hive, key, value), data.clone());
            Ok(())
        }
        fn delete(&self, hive: Hive, key: &str, value: &str) -> Result<()> {
            self.values.borrow_mut().remove(&k(hive, key, value));
            Ok(())
        }
        fn active_power_scheme(&self) -> Option<String> {
            self.scheme.borrow().clone()
        }
        fn set_power_scheme(&self, guid: &str) -> Result<()> {
            *self.scheme.borrow_mut() = Some(guid.to_string());
            Ok(())
        }
    }

    fn store(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "ferrosweep-tweaks-{tag}-{}.json",
            std::process::id()
        ));
        let _ = fs::remove_file(&p);
        p
    }

    #[test]
    fn apply_then_undo_restores_exactly() {
        let sys = FakeSystem::default();
        let f = store("restore");
        // One value existed with a different setting, the others did not exist.
        sys.write(
            Hive::CurrentUser,
            CDM,
            "SystemPaneSuggestionsEnabled",
            &RegData::Dword(1),
        )
        .unwrap();
        let tweak = find("suggestions").unwrap();
        assert_eq!(state(&sys, tweak), State::NotApplied);

        apply(&sys, &f, "suggestions").unwrap();
        assert_eq!(state(&sys, tweak), State::Applied);
        assert!(status(&sys, &f)
            .iter()
            .any(|s| s.tweak.id == "suggestions" && s.undoable));

        undo(&sys, &f, "suggestions").unwrap();
        assert_eq!(
            sys.read(Hive::CurrentUser, CDM, "SystemPaneSuggestionsEnabled"),
            Some(RegData::Dword(1))
        );
        assert_eq!(
            sys.read(Hive::CurrentUser, CDM, "SilentInstalledAppsEnabled"),
            None,
            "missing before, missing after"
        );
        assert_eq!(sys.values.borrow().len(), 1);
        assert!(load(&f).unwrap().applied.is_empty());

        // A string value comes back as the same string.
        sys.write(
            Hive::CurrentUser,
            r"Control Panel\Desktop",
            "MenuShowDelay",
            &RegData::Sz("400".into()),
        )
        .unwrap();
        apply(&sys, &f, "menu-delay").unwrap();
        assert_eq!(
            sys.read(Hive::CurrentUser, r"Control Panel\Desktop", "MenuShowDelay"),
            Some(RegData::Sz("100".into()))
        );
        undo(&sys, &f, "menu-delay").unwrap();
        assert_eq!(
            sys.read(Hive::CurrentUser, r"Control Panel\Desktop", "MenuShowDelay"),
            Some(RegData::Sz("400".into()))
        );
        let _ = fs::remove_file(&f);
    }

    #[test]
    fn applying_twice_keeps_the_original_record() {
        let sys = FakeSystem::default();
        let f = store("twice");
        sys.write(
            Hive::CurrentUser,
            ADVANCED,
            "HideFileExt",
            &RegData::Dword(1),
        )
        .unwrap();
        apply(&sys, &f, "file-extensions").unwrap();
        apply(&sys, &f, "file-extensions").unwrap();
        let records = load(&f).unwrap();
        assert_eq!(records.applied.len(), 1);
        assert_eq!(
            records.applied[0].previous,
            Previous::Registry(vec![PreviousValue {
                hive: Hive::CurrentUser,
                key: ADVANCED.into(),
                value: "HideFileExt".into(),
                data: Some(RegData::Dword(1)),
            }])
        );
        undo(&sys, &f, "file-extensions").unwrap();
        assert_eq!(
            sys.read(Hive::CurrentUser, ADVANCED, "HideFileExt"),
            Some(RegData::Dword(1))
        );
        let _ = fs::remove_file(&f);
    }

    #[test]
    fn partly_applied_is_detected() {
        let sys = FakeSystem::default();
        sys.write(
            Hive::CurrentUser,
            r"System\GameConfigStore",
            "GameDVR_Enabled",
            &RegData::Dword(0),
        )
        .unwrap();
        assert_eq!(state(&sys, find("game-dvr").unwrap()), State::Partly);
    }

    #[test]
    fn power_plan_apply_and_undo() {
        let sys = FakeSystem::default();
        let f = store("power");
        let balanced = "381b4222-f694-41f0-9685-ff5bb260df2e";
        *sys.scheme.borrow_mut() = Some(balanced.into());
        let tweak = find("power-plan").unwrap();
        assert_eq!(state(&sys, tweak), State::NotApplied);
        apply(&sys, &f, "power-plan").unwrap();
        assert_eq!(state(&sys, tweak), State::Applied);
        undo(&sys, &f, "power-plan").unwrap();
        assert_eq!(sys.active_power_scheme().as_deref(), Some(balanced));
        let _ = fs::remove_file(&f);
    }

    #[test]
    fn undo_needs_a_record_and_a_known_id() {
        let sys = FakeSystem::default();
        let f = store("norecord");
        // Applied outside Ferrosweep: no saved state, so no guessing.
        sys.write(Hive::CurrentUser, ADVANCED, "Hidden", &RegData::Dword(1))
            .unwrap();
        let err = undo(&sys, &f, "hidden-files").unwrap_err().to_string();
        assert!(err.contains("not applied by Ferrosweep"), "{err}");
        let err = undo(&sys, &f, "explorer-this-pc").unwrap_err().to_string();
        assert!(err.contains("is not applied"), "{err}");
        let err = apply(&sys, &f, "make-it-fast").unwrap_err().to_string();
        assert!(
            err.contains("unknown tweak") && err.contains("startup-delay"),
            "{err}"
        );
    }

    #[test]
    fn failures_mention_administrator_rights_and_stay_undoable() {
        let sys = FakeSystem {
            fail_hklm: true,
            ..Default::default()
        };
        let f = store("admin");
        let err = format!("{:#}", apply(&sys, &f, "telemetry").unwrap_err());
        assert!(err.contains("administrator"), "{err}");
        // The previous state was saved before anything was changed.
        assert_eq!(load(&f).unwrap().applied.len(), 1);
        let _ = fs::remove_file(&f);
    }

    #[test]
    fn undo_all_undoes_everything() {
        let sys = FakeSystem::default();
        let f = store("all");
        *sys.scheme.borrow_mut() = Some("381b4222-f694-41f0-9685-ff5bb260df2e".into());
        for id in ["startup-delay", "transparency", "power-plan"] {
            apply(&sys, &f, id).unwrap();
        }
        let done = undo_all(&sys, &f).unwrap();
        assert_eq!(done, vec!["power-plan", "transparency", "startup-delay"]);
        assert!(sys.values.borrow().is_empty());
        assert_eq!(
            sys.active_power_scheme().as_deref(),
            Some("381b4222-f694-41f0-9685-ff5bb260df2e")
        );
        let _ = fs::remove_file(&f);
    }

    #[test]
    fn store_round_trip() {
        let f = store("roundtrip");
        let records = Records {
            applied: vec![
                Record {
                    id: "menu-delay".into(),
                    applied_unix: 5,
                    previous: Previous::Registry(vec![PreviousValue {
                        hive: Hive::CurrentUser,
                        key: "k".into(),
                        value: "v".into(),
                        data: Some(RegData::Sz("400".into())),
                    }]),
                },
                Record {
                    id: "power-plan".into(),
                    applied_unix: 6,
                    previous: Previous::PowerPlan(None),
                },
            ],
        };
        save(&f, &records).unwrap();
        assert_eq!(load(&f).unwrap(), records);
        let _ = fs::remove_file(&f);
        assert_eq!(
            load(&f).unwrap(),
            Records::default(),
            "a missing file means nothing applied"
        );
    }

    #[test]
    fn parses_powercfg_output() {
        assert_eq!(
            parse_power_scheme(
                "Power Scheme GUID: 381b4222-f694-41f0-9685-ff5bb260df2e  (Balanced)\r\n"
            )
            .as_deref(),
            Some("381b4222-f694-41f0-9685-ff5bb260df2e")
        );
        assert_eq!(
            parse_power_scheme("GUID du mode de gestion : 8C5E7FDA-E8BF-4A96-9A85-A6E23A8C635C  (Performances élevées)").as_deref(),
            Some(HIGH_PERFORMANCE)
        );
        assert_eq!(parse_power_scheme("nothing here"), None);
    }

    #[test]
    fn catalog_is_sane() {
        let mut ids = std::collections::HashSet::new();
        for t in catalog() {
            assert!(ids.insert(t.id), "duplicate id {}", t.id);
            assert!(!t.name.is_empty() && t.description.len() > 30, "{}", t.id);
            assert!(
                ["at once", "after signing out", "after a restart"].contains(&t.applies),
                "{}",
                t.id
            );
            if let Action::Registry(settings) = t.action {
                assert!(!settings.is_empty(), "{}", t.id);
                if settings.iter().any(|s| s.hive == Hive::LocalMachine) {
                    assert!(t.needs_admin, "{} writes HKLM", t.id);
                }
            }
        }
        assert!(catalog().len() >= 16);
        assert!(system().is_none() == cfg!(not(windows)));
    }
}
