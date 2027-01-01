//! İndirilen kapakların diskteki kopyaları: aynı resim için internete bir daha çıkılmaz.
//!
//! Her resim, adresinin özetiyle adlandırılmış bir dosya. Toplam boyut sınırı aşınca en uzun
//! süredir bakılmayanlar siliniyor.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime};

use sha1::{Digest, Sha1};

use crate::session;

const LIMIT: u64 = 48 * 1024 * 1024;
/// Klasör her seferinde değil, bu kadar yeni resim yazıldıkça toparlanır.
const CHECK_EVERY: u64 = 6 * 1024 * 1024;
/// Bakılan resmin tarihi en çok bu sıklıkta yenilenir.
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Son toparlamadan beri yazılan. Baştan dolu ki açılıştan sonraki ilk yazışta da bakılsın.
static WRITTEN: AtomicU64 = AtomicU64::new(CHECK_EVERY);

fn folder() -> PathBuf {
    session::data_dir().join("kapaklar")
}

fn name(address: &str) -> String {
    Sha1::digest(address).iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn read(address: &str) -> Option<Vec<u8>> {
    read_from(&folder(), address)
}

fn read_from(folder: &Path, address: &str) -> Option<Vec<u8>> {
    let path = folder.join(name(address));
    let bytes = fs::read(&path).ok()?;
    let seen = fs::metadata(&path).and_then(|about| about.modified()).ok();
    if seen.and_then(|seen| seen.elapsed().ok()).is_some_and(|age| age > DAY) {
        let file = File::options().write(true).open(&path);
        let _ = file.and_then(|file| file.set_modified(SystemTime::now()));
    }
    Some(bytes)
}

/// Yazılamazsa sorun değil, bir dahaki sefere yine indirilir.
pub fn write(address: &str, bytes: &[u8]) {
    let folder = folder();
    if write_to(&folder, address, bytes).is_err() {
        return;
    }
    let written = WRITTEN.fetch_add(bytes.len() as u64, Ordering::Relaxed);
    if written >= CHECK_EVERY {
        WRITTEN.store(0, Ordering::Relaxed);
        tidy(&folder, LIMIT);
    }
}

fn write_to(folder: &Path, address: &str, bytes: &[u8]) -> std::io::Result<()> {
    fs::create_dir_all(folder)?;
    // Yarım kalmış dosya okunmasın; aynı resmi iki thread birden de yazabilir.
    let new = folder.join(format!("{}.{:?}.yeni", name(address), thread::current().id()));
    fs::write(&new, bytes)?;
    fs::rename(new, folder.join(name(address)))
}

pub fn remove(address: &str) {
    let _ = fs::remove_file(folder().join(name(address)));
}

/// Oturum kapanınca hepsi gider; aralarında hesabın fotoğrafı da var.
pub fn clear() {
    let _ = fs::remove_dir_all(folder());
}

/// Sınır aşıldıysa en eskilerden başlayıp dörtte üçüne kadar indirir.
fn tidy(folder: &Path, limit: u64) {
    let files = fs::read_dir(folder).into_iter().flatten().flatten().filter_map(|file| {
        let about = file.metadata().ok()?;
        Some((about.modified().ok()?, about.len(), file.path()))
    });
    let mut files = files.collect::<Vec<_>>();
    let mut total = files.iter().map(|(_, size, _)| size).sum::<u64>();
    if total <= limit {
        return;
    }
    files.sort();
    for (_, size, path) in files {
        if total <= limit / 4 * 3 {
            return;
        }
        if fs::remove_file(path).is_ok() {
            total -= size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_recent_ones() {
        let folder = std::env::temp_dir().join(format!("tini-kapak-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        assert_eq!(read_from(&folder, "a"), None);
        for (i, address) in ["a", "b", "c", "d"].into_iter().enumerate() {
            write_to(&folder, address, &[i as u8; 100]).unwrap();
            let file = File::options().write(true).open(folder.join(name(address))).unwrap();
            let days = 10 - i as u32;
            file.set_modified(SystemTime::now() - DAY * days).unwrap();
        }
        // "a" en eskisiydi ama az önce bakıldı; sıra "b"de.
        assert_eq!(read_from(&folder, "a"), Some(vec![0; 100]));
        tidy(&folder, 400);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 4, "sınırdayken silmemeli");
        tidy(&folder, 399);
        let left = ["a", "b", "c", "d"].map(|address| read_from(&folder, address).is_some());
        assert_eq!(left, [true, false, false, true]);
        fs::remove_dir_all(folder).unwrap();
    }
}
