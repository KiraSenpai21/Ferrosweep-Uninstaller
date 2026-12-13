//! Ferrosweep: uninstall Windows programs and clean up what they leave
//! behind. Shared by the command-line (`ferrosweep`) and graphical
//! (`ferrosweep-gui`) programs.

pub mod backup;
pub mod cleaner;
pub mod cmdline;
pub mod disk;
pub mod leftovers;
pub mod matcher;
pub mod model;
pub mod ops;
pub mod platform;
pub mod startup;
pub mod winfmt;
