//! Bilgisayar açılınca başlama: Windows'ta kayıt defteri, macOS'ta LaunchAgent.

/// Bununla açılırsa pencere gösterilmez, saatin yanında beklenir.
pub const QUIET: &str = "--sessiz";

#[cfg(windows)]
#[path = "autostart/windows.rs"]
mod imp;
#[cfg(target_os = "macos")]
#[path = "autostart/macos.rs"]
mod imp;

pub use imp::{follow_program, is_on, set};
