//! Ekran kartıyla çizim: Windows'ta Direct3D 11, macOS'ta Metal. `raster.rs`'in yaptığı işin
//! aynısı, başka yoldan. Ayarlardan açılmadıkça buradaki hiçbir şey çalışmaz.

#[cfg(windows)]
#[path = "gpu/direct3d.rs"]
mod imp;
#[cfg(target_os = "macos")]
#[path = "gpu/metal.rs"]
mod imp;

pub use imp::Gpu;
