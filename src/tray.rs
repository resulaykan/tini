//! Saatin yanındaki (macOS'ta menü çubuğundaki) simge ve menüsü.
//!
//! Uygulama açıkken bir daha çalıştırılırsa yenisi eskisini öne çağırıp kapanır
//! (`wake_running`); açık olanı bulmak da bu modülün işi.

/// Simgeden gelen istekler.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Press {
    Open,
    Toggle,
    Next,
    Previous,
    Quit,
}

#[derive(Clone, Debug, Hash, PartialEq)]
pub struct Song {
    pub title: String,
    pub artist: String,
    pub thumb: Option<String>,
}

#[cfg(windows)]
#[path = "tray/windows.rs"]
mod imp;
#[cfg(target_os = "macos")]
#[path = "tray/macos.rs"]
mod imp;

pub use imp::*;
