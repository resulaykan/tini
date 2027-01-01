//! Klavyedeki ve kulaklıktaki medya tuşları, sistemin ses göstergesindeki şarkı bilgisi.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Play,
    Pause,
    Next,
    Previous,
}

#[cfg(windows)]
#[path = "media/windows.rs"]
mod imp;
#[cfg(target_os = "macos")]
#[path = "media/macos.rs"]
mod imp;

pub use imp::MediaKeys;
