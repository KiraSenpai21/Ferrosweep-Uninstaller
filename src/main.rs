//! Ferrosweep: one program for both uses. Started without a command (for
//! example by double-clicking it) it opens its window; given a command
//! (`ferrosweep uninstall …`) it works in the terminal.

// A window program on Windows, so double-clicking it never flashes a
// console. Commands attach to the terminal they were started from.
#![cfg_attr(all(windows, feature = "gui"), windows_subsystem = "windows")]

mod cli;
#[cfg(feature = "gui")]
mod gui;

fn main() {
    #[cfg(feature = "gui")]
    {
        let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
        let demo = args.len() == 1 && args[0] == "--demo";
        if args.is_empty() || demo {
            if let Err(e) = gui::run(demo) {
                // Started from a terminal, this is where the error can be read.
                attach_console();
                eprintln!("error: could not open the window: {e}");
                std::process::exit(1);
            }
            return;
        }
        attach_console();
    }
    cli::main();
}

/// Print to the terminal Ferrosweep was started from. A window program has
/// no console of its own; output that is already redirected (to a pipe or a
/// file) is left as it is.
#[cfg(feature = "gui")]
fn attach_console() {
    #[cfg(windows)]
    // SAFETY: plain Win32 calls with no pointers.
    unsafe {
        use windows_sys::Win32::System::Console::{
            AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE,
        };
        if GetStdHandle(STD_OUTPUT_HANDLE).is_null() && AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
            // The shell has already printed its prompt; start on a new line.
            println!();
        }
    }
}
