//! Microsoft Store (MSIX/AppX) apps: listing them, removing them and
//! finding their logos. Windows installs these packages itself, into the
//! protected `WindowsApps` folder, and removes them as a whole; the parts
//! here that need Windows run through PowerShell, the rest is plain logic.

use crate::cmdline::Command;
use crate::model::{InstalledApp, StorePackage};
use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// Lists the current user's Store apps through Windows' own package
/// manager, as JSON. Frameworks and resource packs are left out; display
/// names come out already translated (no `ms-resource:` strings).
pub const LIST_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
[void][Windows.Management.Deployment.PackageManager, Windows.Management.Deployment, ContentType = WindowsRuntime]
$pm = New-Object Windows.Management.Deployment.PackageManager
$main = [Windows.Management.Deployment.PackageTypes]::Main
$out = foreach ($p in $pm.FindPackagesForUserWithPackageTypes('', $main)) {
  $o = [ordered]@{ FullName = $p.Id.FullName; FamilyName = $p.Id.FamilyName; Name = $p.Id.Name }
  try { $o.DisplayName = $p.DisplayName } catch {}
  try { $o.Publisher = $p.PublisherDisplayName } catch {}
  try { $v = $p.Id.Version; $o.Version = "$($v.Major).$($v.Minor).$($v.Build).$($v.Revision)" } catch {}
  try { $o.Location = $p.InstalledLocation.Path } catch {}
  try { if ($p.Logo) { $o.Logo = $p.Logo.LocalPath } } catch {}
  try { $o.SignatureKind = [string]$p.SignatureKind } catch {}
  try { $o.Installed = $p.InstalledDate.ToString('yyyyMMdd') } catch {}
  [pscustomobject]$o
}
ConvertTo-Json -InputObject @($out) -Compress
"#;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Raw {
    full_name: String,
    family_name: String,
    name: String,
    display_name: Option<String>,
    publisher: Option<String>,
    version: Option<String>,
    location: Option<String>,
    logo: Option<String>,
    signature_kind: Option<String>,
    installed: Option<String>,
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Read the listing script's output.
pub fn parse_list(json: &str) -> Result<Vec<InstalledApp>> {
    let json = json.trim().trim_start_matches('\u{feff}');
    if json.is_empty() {
        return Ok(Vec::new());
    }
    // A lone object instead of a list, just in case.
    let raws: Vec<Raw> = if json.starts_with('{') {
        vec![serde_json::from_str(json).context("reading the Store app list")?]
    } else {
        serde_json::from_str(json).context("reading the Store app list")?
    };
    Ok(raws
        .into_iter()
        .filter(|r| is_valid_full_name(&r.full_name))
        .map(to_app)
        .collect())
}

fn to_app(r: Raw) -> InstalledApp {
    let name = non_empty(r.display_name)
        .filter(|n| !n.starts_with("ms-resource:"))
        .unwrap_or_else(|| r.name.clone());
    // Windows' own packages can't be removed; treat them like system
    // components (hidden unless asked for).
    let is_system = r
        .signature_kind
        .as_deref()
        .is_some_and(|k| k.eq_ignore_ascii_case("System"));
    InstalledApp {
        id: r.full_name.clone(),
        name,
        version: non_empty(r.version),
        publisher: non_empty(r.publisher).filter(|p| !p.starts_with("ms-resource:")),
        // Never the WindowsApps folder: Windows manages it, Ferrosweep must
        // not treat it as a leftover.
        install_location: None,
        uninstall_string: None,
        quiet_uninstall_string: None,
        install_date: non_empty(r.installed),
        estimated_size_kb: None,
        display_icon: None,
        is_msi: false,
        is_system,
        registry_key: None,
        store: Some(StorePackage {
            full_name: r.full_name,
            family_name: r.family_name,
            install_dir: non_empty(r.location).map(PathBuf::from),
            logo: non_empty(r.logo).map(PathBuf::from),
        }),
    }
}

/// Package full names only use letters, digits and `._-~`. Checked before
/// a name goes into a command.
pub fn is_valid_full_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-~".contains(c))
}

/// The command that removes a Store app for the current user, as Windows'
/// Settings app does.
pub fn remove_command(pkg: &StorePackage) -> Option<Command> {
    is_valid_full_name(&pkg.full_name).then(|| Command {
        program: "powershell.exe".into(),
        args: format!(
            "-NoProfile -NonInteractive -ExecutionPolicy Bypass -Command \"Remove-AppxPackage -Package '{}'\"",
            pkg.full_name
        ),
    })
}

/// The registry key Windows keeps for each package the user has; it goes
/// when the package is removed.
pub fn repository_key(pkg: &StorePackage) -> String {
    format!(
        r"SOFTWARE\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages\{}",
        pkg.full_name
    )
}

/// The app's data folder (settings, caches), which Windows normally deletes
/// with the app but can leave behind.
pub fn data_dir(pkg: &StorePackage, local_app_data: &Path) -> PathBuf {
    local_app_data.join("Packages").join(&pkg.family_name)
}

/// Pick the logo file. Packages name one file (`Assets\Logo.png`) but store
/// sizes next to it (`Logo.scale-100.png`, `Logo.targetsize-32.png`, …).
/// `files` are the names in the logo's folder.
pub fn pick_logo(logo: &Path, files: &[String]) -> Option<String> {
    let full = logo.to_string_lossy();
    let name = full
        .rsplit(['\\', '/'])
        .next()
        .filter(|n| !n.is_empty())?
        .to_string();
    if files.iter().any(|f| f.eq_ignore_ascii_case(&name)) {
        return Some(name);
    }
    let (stem, ext) = name.rsplit_once('.')?;
    let prefix = format!("{}.", stem.to_lowercase());
    let suffix = format!(".{}", ext.to_lowercase());
    let variants: Vec<&String> = files
        .iter()
        .filter(|f| {
            let l = f.to_lowercase();
            l.starts_with(&prefix) && l.ends_with(&suffix)
        })
        .collect();
    // Plain sizes look best in the list; "unplated" ones have no backplate.
    let preference = [
        "targetsize-32_altform-unplated",
        "targetsize-48_altform-unplated",
        "targetsize-32",
        "targetsize-48",
        "scale-100",
        "scale-200",
        "scale-150",
        "scale-125",
    ];
    for want in preference {
        if let Some(f) = variants
            .iter()
            .find(|f| f.to_lowercase().contains(&format!(".{want}.")))
        {
            return Some((*f).clone());
        }
    }
    variants.first().map(|f| (*f).clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"[
      {"FullName":"Contoso.Widgetron_2.1.0.0_x64__8wekyb3d8bbwe","FamilyName":"Contoso.Widgetron_8wekyb3d8bbwe","Name":"Contoso.Widgetron",
       "DisplayName":"Widgetron","Publisher":"Contoso Ltd.","Version":"2.1.0.0",
       "Location":"C:\\Program Files\\WindowsApps\\Contoso.Widgetron_2.1.0.0_x64__8wekyb3d8bbwe",
       "Logo":"C:\\Program Files\\WindowsApps\\Contoso.Widgetron_2.1.0.0_x64__8wekyb3d8bbwe\\Assets\\StoreLogo.png",
       "SignatureKind":"Store","Installed":"20261201"},
      {"FullName":"Microsoft.Windows.ShellExperienceHost_10.0.0.0_neutral_neutral_cw5n1h2txyewy","FamilyName":"Microsoft.Windows.ShellExperienceHost_cw5n1h2txyewy",
       "Name":"Microsoft.Windows.ShellExperienceHost","DisplayName":"ms-resource:PkgDisplayName","SignatureKind":"System"}
    ]"#;

    #[test]
    fn reads_the_package_list() {
        let apps = parse_list(LIST).unwrap();
        assert_eq!(apps.len(), 2);
        let w = &apps[0];
        assert_eq!(w.name, "Widgetron");
        assert_eq!(w.publisher.as_deref(), Some("Contoso Ltd."));
        assert_eq!(w.version.as_deref(), Some("2.1.0.0"));
        assert!(!w.is_system);
        assert!(
            w.install_location.is_none(),
            "WindowsApps must never be a leftover"
        );
        let pkg = w.store.as_ref().unwrap();
        assert_eq!(pkg.family_name, "Contoso.Widgetron_8wekyb3d8bbwe");
        assert!(pkg
            .install_dir
            .as_ref()
            .unwrap()
            .to_string_lossy()
            .contains("WindowsApps"));
        let sys = &apps[1];
        assert!(sys.is_system);
        assert_eq!(
            sys.name, "Microsoft.Windows.ShellExperienceHost",
            "untranslated names fall back to the package name"
        );
        assert!(parse_list("").unwrap().is_empty());
        assert_eq!(
            parse_list(r#"{"FullName":"A.B_1.0.0.0_x64__x","FamilyName":"A.B_x","Name":"A.B"}"#)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn removal_command_and_name_checks() {
        let apps = parse_list(LIST).unwrap();
        let cmd = remove_command(apps[0].store.as_ref().unwrap()).unwrap();
        assert_eq!(cmd.program, "powershell.exe");
        assert!(cmd.args.contains(
            "Remove-AppxPackage -Package 'Contoso.Widgetron_2.1.0.0_x64__8wekyb3d8bbwe'"
        ));
        assert!(!is_valid_full_name("evil'; Remove-Item C:\\ -Recurse #"));
        assert!(!is_valid_full_name(""));
        let bad = StorePackage {
            full_name: "x' y".into(),
            family_name: "x".into(),
            install_dir: None,
            logo: None,
        };
        assert!(remove_command(&bad).is_none());
    }

    #[test]
    fn picks_a_logo_size() {
        let logo = Path::new(r"C:\Apps\Assets\StoreLogo.png");
        let files = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            pick_logo(logo, &files(&["StoreLogo.png"])).as_deref(),
            Some("StoreLogo.png")
        );
        assert_eq!(
            pick_logo(
                logo,
                &files(&[
                    "StoreLogo.scale-200.png",
                    "StoreLogo.scale-100.png",
                    "Other.png"
                ])
            )
            .as_deref(),
            Some("StoreLogo.scale-100.png")
        );
        assert_eq!(
            pick_logo(
                logo,
                &files(&[
                    "storelogo.scale-100.png",
                    "StoreLogo.targetsize-32_altform-unplated.png"
                ])
            )
            .as_deref(),
            Some("StoreLogo.targetsize-32_altform-unplated.png")
        );
        assert_eq!(pick_logo(logo, &files(&["Other.png"])), None);
    }

    #[test]
    fn data_folder_and_repository_key() {
        let pkg = parse_list(LIST).unwrap().remove(0).store.unwrap();
        let d = data_dir(&pkg, Path::new("/home/me/AppData/Local"));
        assert!(d.ends_with("Packages/Contoso.Widgetron_8wekyb3d8bbwe"));
        assert!(repository_key(&pkg).ends_with(r"\Contoso.Widgetron_2.1.0.0_x64__8wekyb3d8bbwe"));
    }
}
