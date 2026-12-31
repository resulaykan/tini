//! Açılışta otomatik başlama: Windows'ta kayıt defteri, macOS'ta LaunchAgent plist.

/// Bununla açılırsa pencere gösterilmez, menü çubuğunda/saatin yanında beklenir.
pub const QUIET: &str = "--sessiz";

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::path::PathBuf;

    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, WIN32_ERROR};
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW,
        RegGetValueW, RegSetKeyValueW,
    };
    use windows::core::{HSTRING, PCWSTR, w};

    use super::QUIET;
    use crate::install;

    const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
    const APPROVED: PCWSTR =
        w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");

    fn name() -> HSTRING {
        let trial = std::env::var_os("TINI_DATA").is_some();
        if trial { "TiniDeneme".into() } else { "Tini".into() }
    }

    pub fn is_on() -> bool {
        command().is_some() && !is_blocked()
    }

    pub fn set(on: bool) -> Result<(), String> {
        let done = if on { write(&own_command()?) } else { delete(RUN) };
        let done = done.and_then(|()| delete(APPROVED));
        done.map_err(|e| e.to_string())
    }

    pub fn follow_program() {
        let Some(old) = command() else { return };
        let gone = program(&old).is_some_and(|path| !path.exists());
        if (gone || install::is_installed()) && let Ok(new) = own_command() {
            let _ = write(&new);
        }
    }

    fn own_command() -> Result<String, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        Ok(format!("\"{}\" {QUIET}", exe.display()))
    }

    pub(super) fn program(command: &str) -> Option<PathBuf> {
        Some(command.strip_prefix('"')?.split_once('"')?.0.into())
    }

    fn command() -> Option<String> {
        let mut text = [0u16; 1024];
        let mut size = size_of_val(&text) as u32;
        let result = unsafe {
            let text = Some(text.as_mut_ptr().cast::<c_void>());
            RegGetValueW(HKEY_CURRENT_USER, RUN, &name(), RRF_RT_REG_SZ, None, text, Some(&mut size))
        };
        result.ok().ok()?;
        let length = text.iter().position(|unit| *unit == 0)?;
        String::from_utf16(&text[..length]).ok()
    }

    fn is_blocked() -> bool {
        let mut state = [0u8; 12];
        let mut size = size_of_val(&state) as u32;
        let result = unsafe {
            let state = Some(state.as_mut_ptr().cast::<c_void>());
            RegGetValueW(HKEY_CURRENT_USER, APPROVED, &name(), RRF_RT_REG_BINARY, None, state, Some(&mut size))
        };
        result.is_ok() && state[0] & 1 == 1
    }

    fn write(command: &str) -> windows::core::Result<()> {
        let text = command.encode_utf16().chain([0]).collect::<Vec<_>>();
        let data = Some(text.as_ptr().cast::<c_void>());
        let size = size_of_val(&text[..]) as u32;
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, RUN, &name(), REG_SZ.0, data, size) }.ok()
    }

    fn delete(key: PCWSTR) -> windows::core::Result<()> {
        match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key, &name()) } {
            WIN32_ERROR(0) | ERROR_FILE_NOT_FOUND => Ok(()),
            error => error.ok(),
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::fs;
    use std::path::PathBuf;

    use super::QUIET;

    fn label() -> &'static str {
        if std::env::var_os("TINI_DATA").is_some() {
            "com.tini.deneme"
        } else {
            "com.tini.app"
        }
    }

    fn plist_path() -> Option<PathBuf> {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        Some(home.join("Library/LaunchAgents").join(format!("{}.plist", label())))
    }

    pub fn is_on() -> bool {
        plist_path().is_some_and(|p| p.is_file())
    }

    pub fn set(on: bool) -> Result<(), String> {
        let path = plist_path().ok_or("HOME bulunamadı")?;
        if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let exe_xml = xml_escape(&exe.to_string_lossy());
            let content = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
                 <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
                 <plist version=\"1.0\">\n\
                 <dict>\n\
                   <key>Label</key>\n\
                   <string>{}</string>\n\
                   <key>ProgramArguments</key>\n\
                   <array>\n\
                     <string>{exe_xml}</string>\n\
                     <string>{QUIET}</string>\n\
                   </array>\n\
                   <key>RunAtLoad</key>\n\
                   <true/>\n\
                 </dict>\n\
                 </plist>\n",
                label()
            );
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            fs::write(&path, content).map_err(|e| e.to_string())?;
        } else if path.exists() {
            fs::remove_file(&path).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn follow_program() {
        if is_on() {
            let _ = set(true);
        }
    }

    fn xml_escape(s: &str) -> String {
        s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
    }
}

pub use imp::{follow_program, is_on, set};
