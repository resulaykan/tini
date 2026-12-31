//! Kurulum yardımcıları: Windows'ta kendini kurma, macOS'ta `/Applications/Tını.app` denetimi.

#[cfg(windows)]
mod windows_impl {

    use std::fs;
    use std::os::windows::ffi::OsStringExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, IPersistFile,
    };
    use windows::Win32::UI::Shell::{
        FOLDERID_Desktop, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellLink,
    };
    use windows::core::{HSTRING, Interface, w};

    use crate::{repair, session, tray, update};

    /// Yalnızca `paketle.ps1` ile hazırlanan dosya kendini kurar; `cargo run` kurmaz.
    const PACKAGED: bool = option_env!("TINI_PAKET").is_some();
    /// Kurulu kopya bununla açılınca "kuruldu" bildirimi çıkar.
    pub const INSTALLED: &str = "--kuruldu";

    fn home() -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"Programs\Tini\Tini.exe"))
    }

    /// Çalışan bu dosya kurulu kopyanın kendisi mi?
    pub fn is_installed() -> bool {
        let same = |home: PathBuf| Some(home.canonicalize().ok()? == std::env::current_exe().ok()?.canonicalize().ok()?);
        home().and_then(same).unwrap_or(false)
    }

    /// Gerekiyorsa kendini kurar ve kurulu kopyayı açar. `true`: bu kopyanın işi bitti.
    /// Kurulamazsa Tını yine açılır, yalnızca indirildiği yerden.
    pub fn hand_over(args: &[String]) -> bool {
        if !PACKAGED || is_installed() {
            return false;
        }
        let (Some(home), Ok(here)) = (home(), std::env::current_exe()) else { return false };
        let folder = home.parent().unwrap_or(&home);
        let Ok(new) = place(&here, &home, update::VERSION) else { return false };
        if new {
            tray::close_running();
        }
        let _ = add_shortcut(&home); // olmazsa da Tını açılsın
        // Çalışma klasörü indirilenlerde kalırsa kullanıcı o klasörü silemez.
        let mut command = Command::new(&home);
        command.args(new.then_some(INSTALLED)).args(args).current_dir(folder).spawn().is_ok()
    }

    /// Dosyayı kurulu yerine koyar. Oradaki aynı ya da daha yeniyse dokunmaz, `false` döner.
    fn place(here: &Path, home: &Path, version: &str) -> std::io::Result<bool> {
        let there = home.exists();
        if there && update::version_of(home).is_some_and(|old| !repair::is_newer(version, &old)) {
            return Ok(false);
        }
        fs::create_dir_all(home.parent().unwrap_or(home))?;
        let new = update::beside(home, ".yeni.exe");
        // `fs::copy` indirilen dosyanın "internetten geldi" işaretini de taşır, Windows kısayola
        // her basışta yeniden sorardı; kullanıcı bu dosyayı açarken zaten onayladı.
        let outcome = fs::read(here).and_then(|bytes| fs::write(&new, bytes)).and_then(|()| {
            if there { update::swap(&new, home) } else { repair::rename(&new, home) }
        });
        let _ = fs::remove_file(new);
        outcome.map(|()| true)
    }

    fn add_shortcut(home: &Path) -> Result<(), String> {
        let path = desktop().ok_or("masaüstü bulunamadı")?.join("Tını.lnk");
        // SAFETY: bütün yazılar çağrılar bitene kadar yaşıyor. COM bu thread'de zaten açıksa
        // ikinci açılış zararsız.
        let save = || unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&HSTRING::from(home))?;
            link.SetWorkingDirectory(&HSTRING::from(home.parent().unwrap_or(home)))?;
            link.SetDescription(w!("YouTube Music"))?;
            link.cast::<IPersistFile>()?.Save(&HSTRING::from(path.as_path()), true)
        };
        save().map_err(|e: windows::core::Error| e.message())
    }

    /// Masaüstü OneDrive'a taşınmış olabilir, yerini Windows'a soruyoruz.
    fn desktop() -> Option<PathBuf> {
        // Denemeler (ayrı veri klasörü) kullanıcının masaüstüne dokunmasın.
        if std::env::var_os("TINI_DATA").is_some() {
            let folder = session::data_dir().join("Masaüstü");
            return fs::create_dir_all(&folder).ok().map(|()| folder);
        }
        // SAFETY: dönen yazı bizim; kopyaladıktan sonra geri veriyoruz.
        unsafe {
            let path = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None).ok()?;
            let copy = std::ffi::OsString::from_wide(path.as_wide());
            CoTaskMemFree(Some(path.0.cast()));
            Some(copy.into())
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn puts_itself_in_place() {
            let folder = std::env::temp_dir().join(format!("tini kurulum Şığ {}", std::process::id()));
            fs::create_dir_all(&folder).unwrap();
            let (here, home) = (folder.join("Tini (1).exe"), folder.join(r"Programs\Tini\Tini.exe"));
            fs::write(&here, "yeni").unwrap();
            assert!(place(&here, &home, "1.0.0").unwrap(), "ilk kurulum");
            assert_eq!(fs::read_to_string(&home).unwrap(), "yeni");
            // Çalışmayan, sürümünü söylemeyen kopyanın üstüne yazılmalı.
            fs::write(&here, "daha yeni").unwrap();
            assert!(place(&here, &home, "1.0.0").unwrap());
            assert_eq!(fs::read_to_string(&home).unwrap(), "daha yeni");
            assert_eq!(fs::read_to_string(&here).unwrap(), "daha yeni", "indirilen dosya yerinde kalmalı");
            assert!(!update::beside(&home, ".yeni.exe").exists(), "artık kaldı");
            fs::remove_dir_all(folder).unwrap();
        }
    }
}

#[cfg(windows)]
pub use windows_impl::{INSTALLED, hand_over, is_installed};

#[cfg(not(windows))]
pub const INSTALLED: &str = "--kuruldu";

#[cfg(not(windows))]
pub fn is_installed() -> bool {
    std::env::current_exe()
        .ok()
        .is_some_and(|p| p.to_string_lossy().contains("/Applications/"))
}

#[cfg(not(windows))]
pub fn hand_over(_args: &[String]) -> bool {
    false
}
