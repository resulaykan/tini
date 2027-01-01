//! Tını'nın kendi yeni sürümünü GitHub'dan çekip kurar.
//!
//! Windows açık bir programın dosyasını sildirmiyor ama adını değiştirtiyor. Yenisi exe'nin
//! yanına iner, özeti tutuyor mu ve çalışıyor mu diye bakılır, sonra eskisinin yerine geçer.
//! Açık olan Tını eskisiyle sürer; yenisi bir sonraki açılışta başlar.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::repair::{self, Progress, Release};
use crate::tray;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Sürümünü yazıp kapanır; inen dosyanın sağlam olduğu böyle anlaşılıyor.
pub const TELL_VERSION: &str = "--surum";
/// Eskisi kapanana kadar bekleyip açılır.
pub const RESTARTED: &str = "--yeniden";

/// Yalnızca hazır exe'lerin durduğu, herkese açık depo.
#[cfg(windows)]
const LATEST: &str = "https://api.github.com/repos/resulaykan/tini-indir/releases/latest";
#[cfg(windows)]
const HOME: &str = "https://github.com/resulaykan/tini-indir/releases/download/";
#[cfg(windows)]
const PACKAGE: &str = "Tini.exe";
/// Her sürümde neyin değiştiği.
pub const CHANGES: &str = "https://github.com/resulaykan/tini-indir/releases";

/// Bundan yeni bir sürüm varsa onu döner.
#[cfg(windows)]
pub fn look(agent: &ureq::Agent) -> Result<Option<Release>, String> {
    // GitHub adını söylemeyen programa yanıt vermiyor.
    let answer = agent.get(LATEST).header("User-Agent", "Tini").call();
    let page = answer
        .map_err(|e| format!("GitHub adresine ulaşılamadı: {e}"))?
        .body_mut()
        .read_json()
        .map_err(|e| format!("Yanıt okunamadı: {e}"))?;
    let release = Release::parse(&page, HOME, PACKAGE).ok_or("Yayımlanmış sürüm bulunamadı")?;
    Ok(Some(release).filter(|release| release.is_newer_than(Some(VERSION))))
}

/// Depoda Mac için hazır paket yok; orada yeni sürüm kaynaktan derleniyor.
#[cfg(not(windows))]
pub fn look(_agent: &ureq::Agent) -> Result<Option<Release>, String> {
    Ok(None)
}

/// `exe`nin yerine yenisini koyar. Bir adım tutmazsa eskisi olduğu gibi kalır.
pub fn install(
    agent: &ureq::Agent,
    exe: &Path,
    release: &Release,
    progress: &Progress,
    changed: impl Fn(),
) -> Result<(), String> {
    progress.expect(release.size);
    let new = beside(exe, ".yeni.exe"); // sonu .exe olmazsa Windows çalıştırmıyor
    let outcome = repair::download(agent, release, &new, progress, changed)
        .and_then(|()| match version_of(&new) {
            Some(version) if version == release.version => Ok(()),
            _ => Err("İnen sürüm bu bilgisayarda çalışmadı".into()),
        })
        .and_then(|()| swap(&new, exe).map_err(|e| format!("Yeni sürüm yerine konamadı: {e}")));
    let _ = fs::remove_file(new);
    outcome
}

/// Çalıştırıp sürümünü sorar.
pub fn version_of(exe: &Path) -> Option<String> {
    let output = repair::quiet(Command::new(exe).arg(TELL_VERSION)).output().ok()?;
    Some(String::from_utf8(output.stdout).ok()?.trim().to_owned())
}

/// `exe` açık bile olsa yerine `new` geçer; eskisi bir sonraki açılışta silinir.
pub fn swap(new: &Path, exe: &Path) -> std::io::Result<()> {
    let old = beside(exe, ".eski");
    let _ = fs::remove_file(&old);
    repair::rename(exe, &old)?;
    repair::rename(new, exe).inspect_err(|_| {
        let _ = repair::rename(&old, exe);
    })
}

pub fn beside(exe: &Path, end: &str) -> PathBuf {
    let mut name = OsString::from(exe);
    name.push(end);
    name.into()
}

/// Önceki güncellemenin artıklarını toplar. Eski kopya kapanırken dosyası birkaç an daha
/// kilitli kalabiliyor; arayüz thread'inden çağırma.
pub fn tidy() {
    let Ok(exe) = std::env::current_exe() else { return };
    for left in [".eski", ".yeni.exe"].map(|end| beside(&exe, end)) {
        for _ in 0..20 {
            if !left.exists() || fs::remove_file(&left).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

/// Yeni kopyayı başlatır; o, bu kapanana kadar bekler.
pub fn restart() -> Result<(), String> {
    let start = |exe| Command::new(exe).arg(RESTARTED).spawn();
    std::env::current_exe().and_then(start).map(|_| ()).map_err(|e| format!("Yeniden başlatılamadı: {e}"))
}

pub fn wait_for_old() {
    let start = Instant::now();
    while tray::is_running() && start.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repair::tests::serve;

    /// İnen dosya bozuksa ya da çalışmıyorsa eldekine dokunulmamalı.
    #[test]
    fn broken_updates_leave_the_old_one() {
        let folder = std::env::temp_dir().join(format!("tini güncelle Şığ {}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let exe = folder.join("Tini.exe");
        fs::write(&exe, "eski").unwrap();
        let agent = crate::http_agent();
        let install = |release: Release| install(&agent, &exe, &release, &Progress::default(), || ());
        let bytes = || b"calismayan bir dosya".to_vec();
        let error = install(serve("9.0.0".into(), bytes(), |bytes| bytes[3] ^= 1)).unwrap_err();
        assert!(error.contains("özetle uyuşmuyor"), "{error}");
        let error = install(serve("9.0.0".into(), bytes(), |_| ())).unwrap_err();
        assert!(error.contains("çalışmadı"), "{error}");
        assert_eq!(fs::read_to_string(&exe).unwrap(), "eski");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1, "artık kaldı");

        let new = folder.join("yeni");
        fs::write(&new, "yeni").unwrap();
        swap(&new, &exe).unwrap();
        assert_eq!(fs::read_to_string(&exe).unwrap(), "yeni");
        assert_eq!(fs::read_to_string(beside(&exe, ".eski")).unwrap(), "eski");
        assert!(swap(&new, &exe).is_err(), "olmayan dosya konmuş");
        assert_eq!(fs::read_to_string(&exe).unwrap(), "yeni", "eldeki geri gelmedi");
        fs::remove_dir_all(folder).unwrap();
    }
}
