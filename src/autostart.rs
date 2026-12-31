//! Windows açılınca başlama: kayıt defterindeki `Run` anahtarına bir satır.
//!
//! Yalnızca bu kullanıcıyı etkiler, yönetici izni istemez. Görev Yöneticisi'nin
//! "Başlangıç" sekmesi de bu satırı gösterir; oradan kapatılırsa Windows bunu ayrı bir
//! yere yazıyor, ona da bakıyoruz.

use std::ffi::c_void;
use std::path::PathBuf;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW,
    RegSetKeyValueW,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::install;

/// Bununla açılırsa pencere gösterilmez, saatin yanında beklenir.
pub const QUIET: &str = "--sessiz";

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const APPROVED: PCWSTR =
    w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");

/// Denemeler (ayrı veri klasörü) kullanıcının satırına dokunmasın.
fn name() -> HSTRING {
    let trial = std::env::var_os("TINI_DATA").is_some();
    if trial { "TiniDeneme".into() } else { "Tini".into() }
}

/// Windows açılınca Tını başlayacak mı?
pub fn is_on() -> bool {
    command().is_some() && !is_blocked()
}

pub fn set(on: bool) -> Result<(), String> {
    let done = if on { write(&own_command()?) } else { delete(RUN) };
    // Görev Yöneticisi'ndeki eski kararı da sil; yoksa açık görünür ama başlamaz.
    let done = done.and_then(|()| delete(APPROVED));
    done.map_err(|e| e.to_string())
}

/// Program başka klasöre taşındıysa satırı yeni yerine çevirir. Eskisi hâlâ yerindeyse yalnızca
/// kurulu kopya sahiplenir: belki de kullanıcı başka bir kopyayı deniyor.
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

/// Tırnak içindeki dosya yolu.
fn program(command: &str) -> Option<PathBuf> {
    Some(command.strip_prefix('"')?.split_once('"')?.0.into())
}

fn command() -> Option<String> {
    let mut text = [0u16; 1024];
    let mut size = size_of_val(&text) as u32;
    // SAFETY: `size` arabelleğin bayt olarak boyu; Windows ondan fazlasını yazmıyor.
    let result = unsafe {
        let text = Some(text.as_mut_ptr().cast::<c_void>());
        RegGetValueW(HKEY_CURRENT_USER, RUN, &name(), RRF_RT_REG_SZ, None, text, Some(&mut size))
    };
    result.ok().ok()?;
    let length = text.iter().position(|unit| *unit == 0)?;
    String::from_utf16(&text[..length]).ok()
}

/// Kullanıcı Görev Yöneticisi'nden kapattıysa ilk bayt tek sayı oluyor.
fn is_blocked() -> bool {
    let mut state = [0u8; 12];
    let mut size = size_of_val(&state) as u32;
    // SAFETY: yukarıdaki gibi.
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
    // SAFETY: yazılar çağrı bitene kadar yaşıyor, `size` tam boyları.
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, RUN, &name(), REG_SZ.0, data, size) }.ok()
}

fn delete(key: PCWSTR) -> windows::core::Result<()> {
    // SAFETY: yalnızca kendi adımızı taşıyan satır siliniyor.
    match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key, &name()) } {
        WIN32_ERROR(0) | ERROR_FILE_NOT_FOUND => Ok(()),
        error => error.ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_program_in_the_command() {
        let command = r#""C:\Bir Klasör\tini.exe" --sessiz"#;
        assert_eq!(program(command), Some(r"C:\Bir Klasör\tini.exe".into()));
        assert_eq!(program("tini.exe"), None);
    }

    /// Kayıt defterine "TiniDeneme" adıyla yazar ve sonunda siler.
    #[test]
    #[ignore = "TINI_DATA ister, kayıt defterine yazar"]
    fn turns_on_and_off() {
        assert_eq!(name(), "TiniDeneme", "önce TINI_DATA ayarlanmalı");
        set(false).unwrap();
        assert!(!is_on());
        set(true).unwrap();
        let written = command().unwrap();
        println!("{written}");
        assert!(is_on() && written.ends_with(QUIET));
        assert_eq!(program(&written).unwrap(), std::env::current_exe().unwrap());

        write(r#""C:\boyle\bir\yer\yok.exe" --sessiz"#).unwrap();
        follow_program();
        assert_eq!(command().unwrap(), written);
        write(r#""C:\Windows\explorer.exe" --sessiz"#).unwrap();
        follow_program();
        assert!(command().unwrap().contains("explorer.exe"), "duran programa dokunulmamalı");

        set(false).unwrap();
        assert!(!is_on() && command().is_none());
        set(false).unwrap(); // iki kez kapatmak hata değil
    }
}
