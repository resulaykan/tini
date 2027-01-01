//! İndirilen uygulamanın kurulması.

#[cfg(windows)]
#[path = "install/windows.rs"]
mod imp;
#[cfg(target_os = "macos")]
#[path = "install/macos.rs"]
mod imp;

pub use imp::*;
