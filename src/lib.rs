//! Ferrosweep: uninstall Windows programs and clean up what they leave
//! behind. Shared by the command-line and graphical sides of the
//! `ferrosweep` program.

pub mod backup;
pub mod cleaner;
pub mod cmdline;
pub mod disk;
pub mod leftovers;
pub mod matcher;
pub mod model;
pub mod ops;
pub mod platform;
pub mod settings;
pub mod startup;
pub mod store;
pub mod tweaks;
pub mod winfmt;
