//! Google oturumu: çerezleri şifreli saklar, isteklere kimlik bilgisi üretir.
//!
//! Çerez, şifre kadar değerlidir; ele geçiren hesaba girmiş sayılır. Bu yüzden diske
//! yalnızca Windows'un DPAPI şifrelemesiyle yazılır (dosyayı ancak aynı Windows
//! kullanıcısı açabilir) ve bu tür bilerek `Debug` türetmez, yanlışlıkla loglanamasın.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha1::{Digest, Sha1};
use wry::cookie::{Cookie, Expiration};

pub const ORIGIN: &str = "https://music.youtube.com";
const TEMP_PREFIX: &str = "cerez-";
/// Oturum Brave'den alındıysa çerezlerin sonunda durur; yenilerken de oraya bakılır.
#[cfg(target_os = "macos")]
const BRAVE_MARK: &str = "# Kaynak: Brave\n";

pub struct Session {
    /// Çerezler, yt-dlp'nin de okuduğu Netscape biçiminde.
    jar: String,
}

impl Session {
    /// Giriş tamamlanmadıysa `None`: kimlik çerezleri ancak girişten sonra oluşur.
    pub fn from_cookies(cookies: &[Cookie<'_>]) -> Option<Self> {
        let mut jar = String::from("# Netscape HTTP Cookie File\n");
        for cookie in cookies {
            let domain = cookie.domain().unwrap_or("youtube.com").trim_start_matches('.');
            let expires = match cookie.expires() {
                Some(Expiration::DateTime(at)) => at.unix_timestamp().max(0),
                _ => 0,
            };
            let path = cookie.path().unwrap_or("/");
            let secure = if cookie.secure().unwrap_or(true) { "TRUE" } else { "FALSE" };
            let (name, value) = (cookie.name(), cookie.value());
            jar += &format!(".{domain}\tTRUE\t{path}\t{secure}\t{expires}\t{name}\t{value}\n");
        }
        let session = Self { jar };
        (session.api_key().is_some() && session.get("LOGIN_INFO").is_some()).then_some(session)
    }

    #[cfg(target_os = "macos")]
    pub fn from_brave(cookies: &[Cookie<'_>]) -> Option<Self> {
        let mut session = Self::from_cookies(cookies)?;
        session.jar.push_str(BRAVE_MARK);
        Some(session)
    }

    #[cfg(target_os = "macos")]
    pub fn is_from_brave(&self) -> bool {
        self.jar.ends_with(BRAVE_MARK)
    }

    pub fn load() -> Option<Self> {
        remove_stale_cookie_files();
        let bytes = dpapi::decrypt(&fs::read(session_file()).ok()?)?;
        Some(Self { jar: String::from_utf8(bytes).ok()? })
    }

    pub fn save(&self) -> Result<(), String> {
        let encrypted = dpapi::encrypt(self.jar.as_bytes()).ok_or("Oturum şifrelenemedi")?;
        fs::create_dir_all(data_dir())
            .and_then(|()| fs::write(session_file(), encrypted))
            .map_err(|e| format!("Oturum kaydedilemedi: {e}"))
    }

    pub fn delete() -> io::Result<()> {
        match fs::remove_file(session_file()) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    pub fn cookie_header(&self) -> String {
        self.pairs().map(|(name, value)| format!("{name}={value}")).collect::<Vec<_>>().join("; ")
    }

    /// YouTube çerezin yanında bir de imza ister: SHA1("<saat> <SAPISID> <site>").
    pub fn authorization(&self) -> String {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        sign(now, self.api_key().unwrap_or_default())
    }

    /// yt-dlp çerezleri ancak düz bir dosyadan okuyabiliyor. Dosya yalnızca yt-dlp
    /// çalışırken durur, dönen değer düşünce silinir.
    pub fn cookie_file(&self) -> io::Result<CookieFile> {
        static NUMBER: AtomicU64 = AtomicU64::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        fs::create_dir_all(data_dir())?;
        let path = data_dir().join(format!("{TEMP_PREFIX}{}-{number}.txt", std::process::id()));
        let file = CookieFile { path }; // yazma yarıda kalsa bile silinsin
        fs::write(&file.path, &self.jar)?;
        Ok(file)
    }

    #[cfg(test)]
    pub fn sample(key: &str) -> Self {
        Self { jar: format!(".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\t{key}\n") }
    }

    fn api_key(&self) -> Option<&str> {
        self.get("SAPISID").or_else(|| self.get("__Secure-3PAPISID"))
    }

    fn get(&self, wanted: &str) -> Option<&str> {
        self.pairs().find(|(name, _)| *name == wanted).map(|(_, value)| value)
    }

    fn pairs(&self) -> impl Iterator<Item = (&str, &str)> {
        self.jar.lines().filter(|line| !line.starts_with('#')).filter_map(|line| {
            let mut fields = line.split('\t').skip(5);
            Some((fields.next()?, fields.next()?))
        })
    }
}

pub struct CookieFile {
    path: PathBuf,
}

impl CookieFile {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for CookieFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn sign(now: u64, key: &str) -> String {
    let digest = Sha1::digest(format!("{now} {key} {ORIGIN}"));
    let hex = digest.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    format!("SAPISIDHASH {now}_{hex}")
}

/// Uygulama çökerse geride kalabilecek düz çerez dosyalarını temizler.
fn remove_stale_cookie_files() {
    let Ok(entries) = fs::read_dir(data_dir()) else { return };
    for entry in entries.flatten() {
        let ours = entry.file_name().to_string_lossy().starts_with(TEMP_PREFIX);
        let age = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        // Yeni dosyayı, açık olan ikinci bir pencere kullanıyor olabilir.
        if ours && age.is_some_and(|age| age > Duration::from_secs(120)) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn session_file() -> PathBuf {
    data_dir().join("oturum.bin")
}

pub fn data_dir() -> PathBuf {
    if let Some(custom) = std::env::var_os("TINI_DATA") {
        return custom.into();
    }
    #[cfg(windows)]
    {
        let base = std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
        base.join("Tini")
    }
    #[cfg(target_os = "macos")]
    {
        let base = std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("Library/Application Support"))
            .unwrap_or_else(std::env::temp_dir);
        base.join("Tini")
    }
}

/// Windows'un kullanıcı hesabına bağlı şifrelemesi.
#[cfg(windows)]
mod dpapi {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };
    use windows::core::PCWSTR;

    pub fn encrypt(data: &[u8]) -> Option<Vec<u8>> {
        let input = blob(data);
        let mut output = CRYPT_INTEGER_BLOB::default();
        // SAFETY: `input` çağrı boyunca yaşayan `data`yı gösteriyor; `output`u Windows ayırıyor.
        unsafe {
            CryptProtectData(
                &input,
                PCWSTR::null(),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
            .ok()?;
            Some(take(output))
        }
    }

    pub fn decrypt(data: &[u8]) -> Option<Vec<u8>> {
        let input = blob(data);
        let mut output = CRYPT_INTEGER_BLOB::default();
        // SAFETY: `encrypt` ile aynı.
        unsafe {
            CryptUnprotectData(
                &input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
            .ok()?;
            Some(take(output))
        }
    }

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr().cast_mut() }
    }

    /// Windows'un ayırdığı belleği kopyalar ve geri verir.
    ///
    /// SAFETY: `blob` başarılı bir DPAPI çağrısından gelmeli ve bir kez kullanılmalı.
    unsafe fn take(blob: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        unsafe {
            let copy = std::slice::from_raw_parts(blob.pbData, blob.cbData as usize).to_vec();
            LocalFree(Some(HLOCAL(blob.pbData.cast())));
            copy
        }
    }
}

/// macOS için kullanıcıya özel (0600 izinli) anahtar + SHA-256 akış şifreleme ve MAC doğrulaması.
#[cfg(target_os = "macos")]
mod dpapi {
    use std::fs;
    use std::io::Read;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use sha2::{Digest, Sha256};

    const MAGIC: &[u8; 4] = b"TN01";

    fn key_file() -> PathBuf {
        super::data_dir().join(".anahtar")
    }

    fn machine_key() -> Option<[u8; 32]> {
        let path = key_file();
        if let Ok(bytes) = fs::read(&path)
            && bytes.len() == 32
        {
            return bytes.try_into().ok();
        }
        let mut key = [0u8; 32];
        fs::File::open("/dev/urandom").ok()?.read_exact(&mut key).ok()?;
        fs::create_dir_all(super::data_dir()).ok()?;
        fs::write(&path, key).ok()?;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        Some(key)
    }

    fn keystream(key: &[u8; 32], nonce: &[u8; 16], len: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(len);
        let mut counter = 0u32;
        while out.len() < len {
            let mut h = Sha256::new();
            h.update(key);
            h.update(nonce);
            h.update(counter.to_le_bytes());
            out.extend_from_slice(&h.finalize());
            counter = counter.wrapping_add(1);
        }
        out.truncate(len);
        out
    }

    fn mac(key: &[u8; 32], nonce: &[u8; 16], cipher: &[u8]) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"TINI-MAC-V1");
        h.update(key);
        h.update(nonce);
        h.update(cipher);
        h.finalize().into()
    }

    pub fn encrypt(data: &[u8]) -> Option<Vec<u8>> {
        let key = machine_key()?;
        let mut nonce = [0u8; 16];
        fs::File::open("/dev/urandom").ok()?.read_exact(&mut nonce).ok()?;
        let stream = keystream(&key, &nonce, data.len());
        let cipher: Vec<u8> = data.iter().zip(stream).map(|(b, k)| b ^ k).collect();
        let tag = mac(&key, &nonce, &cipher);
        let mut out = Vec::with_capacity(4 + 16 + 32 + cipher.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&tag);
        out.extend_from_slice(&cipher);
        Some(out)
    }

    pub fn decrypt(data: &[u8]) -> Option<Vec<u8>> {
        if data.len() < 4 + 16 + 32 || &data[..4] != MAGIC {
            return None;
        }
        let key = machine_key()?;
        let nonce: [u8; 16] = data[4..20].try_into().ok()?;
        let tag: [u8; 32] = data[20..52].try_into().ok()?;
        let cipher = &data[52..];
        let expected = mac(&key, &nonce, cipher);
        // Sabit zamanlı karşılaştırma
        let diff = tag.iter().zip(expected.iter()).fold(0u8, |acc, (a, b)| acc | (a ^ b));
        if diff != 0 {
            return None;
        }
        let stream = keystream(&key, &nonce, cipher.len());
        Some(cipher.iter().zip(stream).map(|(b, k)| b ^ k).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie(name: &'static str, value: &'static str) -> Cookie<'static> {
        Cookie::build((name, value)).domain(".youtube.com").path("/").secure(true).build()
    }

    fn signed_in() -> Session {
        Session::from_cookies(&[cookie("SAPISID", "abc/def"), cookie("LOGIN_INFO", "x=y")]).unwrap()
    }

    #[test]
    fn needs_login_cookies() {
        assert!(Session::from_cookies(&[cookie("PREF", "1")]).is_none());
        assert!(Session::from_cookies(&[cookie("SAPISID", "a")]).is_none());
        assert_eq!(signed_in().cookie_header(), "SAPISID=abc/def; LOGIN_INFO=x=y");
    }

    #[test]
    fn jar_is_netscape_format() {
        let line = signed_in().jar.lines().nth(1).unwrap().to_owned();
        assert_eq!(line, ".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tabc/def");
    }

    /// Beklenen değer: `printf '1700000000 abc/def https://music.youtube.com' | sha1sum`
    #[test]
    fn signature() {
        assert_eq!(
            sign(1_700_000_000, "abc/def"),
            "SAPISIDHASH 1700000000_523b01f033dd8ed738175261f406736fe239c73d"
        );
    }

    #[test]
    fn encryption_round_trip() {
        let secret = b"gizli".as_slice();
        let encrypted = dpapi::encrypt(secret).unwrap();
        assert!(!encrypted.windows(secret.len()).any(|w| w == secret));
        assert_eq!(dpapi::decrypt(&encrypted).unwrap(), secret);
        assert!(dpapi::decrypt(b"bozuk").is_none());
    }
}
