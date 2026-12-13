//! Ferrosweep graphical interface.
//!
//! `ferrosweep-gui --demo` shows sample data and changes nothing, so the
//! interface can be tried on any system.

// No console window behind the GUI in release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod backend;

use std::sync::Arc;

/// The app icon (256 px), used for the window and the top bar.
pub const ICON_PNG: &[u8] = include_bytes!("../../assets/icon.png");

/// Start a new copy of this program with administrator rights (UAC prompt).
/// Returns true if it was started.
pub fn restart_elevated() -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let exe = exe.to_string_lossy().replace('\'', "''");
        let args: Vec<String> = std::env::args()
            .skip(1)
            .map(|a| format!("'{}'", a.replace('\'', "''")))
            .collect();
        let arg_list = if args.is_empty() {
            String::new()
        } else {
            format!(" -ArgumentList {}", args.join(","))
        };
        std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command"])
            .arg(format!(
                "Start-Process -FilePath '{exe}' -Verb RunAs{arg_list}"
            ))
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn main() -> eframe::Result {
    let demo = std::env::args().skip(1).any(|a| a == "--demo");
    let backend: Arc<dyn backend::Backend> = if demo {
        Arc::new(backend::Demo::new())
    } else {
        Arc::new(backend::Real)
    };
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Ferrosweep")
            .with_inner_size([1180.0, 720.0])
            .with_min_inner_size([820.0, 480.0])
            .with_icon(
                eframe::icon_data::from_png_bytes(ICON_PNG).expect("embedded icon is a valid PNG"),
            ),
        ..Default::default()
    };
    eframe::run_native(
        "Ferrosweep",
        options,
        Box::new(move |cc| Ok(Box::new(app::FerroApp::new(cc, backend)))),
    )
}
