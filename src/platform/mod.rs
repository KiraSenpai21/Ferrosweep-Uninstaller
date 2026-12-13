//! Operating-system specific parts: the installed-programs list, the
//! registry and the folders to scan. Only Windows is fully supported;
//! elsewhere the file-based parts still work (useful for development).

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[cfg(not(windows))]
mod other;
#[cfg(not(windows))]
pub use other::*;
