//! Brave'de açık olan YouTube oturumuyla giriş (yalnızca macOS).
//!
//! Google, uygulamaların içine gömülü pencerelerden girişi reddedebiliyor. Bu yolda kullanıcı
//! kendi tarayıcısında giriyor, biz oradaki YouTube çerezlerini alıyoruz.
//!
//! Brave çerezleri bir SQLite dosyasında, anahtarı Anahtar Zinciri'nde duran bir şifreyle saklıyor.
//! O anahtar bütün sitelerin çerezlerini açar; bu yüzden yalnızca YouTube'un satırları okunuyor
//! ve anahtar diske yazılmıyor. İzni macOS, Tını'nın adıyla kullanıcıya soruyor.

use std::ffi::{CString, c_char, c_int, c_void};
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::{Mutex, OnceLock};

use serde_json::Value;
use sha2::{Digest, Sha256};
use wry::cookie::Cookie;
use wry::cookie::time::OffsetDateTime;

use crate::session::{ORIGIN, Session};

const KEY_NAME: &str = "Brave Safe Storage";
const KEY_ACCOUNT: &str = "Brave";
/// Bu satırlar olmadan oturum açılmış sayılmaz; adları şifresiz duruyor.
const QUERY: &str = "SELECT host_key, name, value, encrypted_value, path, is_secure, expires_utc FROM cookies \
    WHERE host_key IN ('.youtube.com', '.music.youtube.com', 'music.youtube.com')";
/// Chromium saati 1601'den, mikrosaniyeyle sayıyor.
const EPOCH_GAP: i64 = 11_644_473_600;

type Key = [u8; 16];

#[derive(Debug, PartialEq)]
enum Problem {
    NotSignedIn,
    /// macOS 27 başka uygulamaların klasörlerini sormadan kapatıyor.
    NoAccess,
    Other(String),
}

pub fn is_installed() -> bool {
    static FOUND: OnceLock<bool> = OnceLock::new();
    *FOUND.get_or_init(|| {
        let own = std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Applications"));
        let folders = [Some(PathBuf::from("/Applications")), own];
        folders.into_iter().flatten().any(|folder| folder.join("Brave Browser.app").exists())
    })
}

/// Düğmeye basılınca. macOS izin sorarken bekler, arayüz thread'inden çağırma.
pub fn sign_in() -> Result<Session, String> {
    let outcome = match read() {
        Err(Problem::NoAccess) => {
            if !ask_folder() {
                return Err("Brave klasörüne izin verilmediği için giriş yapılmadı.".into());
            }
            read()
        }
        outcome => outcome,
    };
    outcome.map_err(|problem| match problem {
        Problem::NoAccess => "İzin verdiğin hâlde macOS, Brave klasörünü Tını'ya açmadı.".into(),
        Problem::NotSignedIn => {
            let _ = Command::new("/usr/bin/open").args(["-b", "com.brave.Browser", ORIGIN]).spawn();
            "Brave'de YouTube Music girişi bulunamadı. Brave'de açılan sayfada giriş yap, yarım dakika \
             sonra yeniden dene."
                .into()
        }
        Problem::Other(why) => why,
    })
}

/// Bütün diski açtırmak yerine yalnızca Brave'in klasörü için izin ister.
fn ask_folder() -> bool {
    let Some(path) = base().and_then(|base| CString::new(base.into_os_string().into_encoded_bytes()).ok()) else {
        return false;
    };
    let message = c"Tını, YouTube oturumunu alabilmek için Brave'in bu klasörüne bakmak istiyor. \
        Başka bir klasöre geçmeden \"İzin Ver\"e bas.";
    // SAFETY: yazılar çağrı boyunca yaşıyor; burası arayüz thread'i değil.
    unsafe { tini_macos_ask_folder(path.as_ptr(), message.as_ptr(), c"İzin Ver".as_ptr()) == 1 }
}

fn base() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    Some(home.join("Library/Application Support/BraveSoftware/Brave-Browser"))
}

/// Oturumun süresi dolunca Brave'deki güncel hâlini alır.
pub fn renew() -> Option<Session> {
    read().ok()
}

fn read() -> Result<Session, Problem> {
    let base = base().ok_or_else(|| Problem::Other("HOME bulunamadı".into()))?;
    for file in cookie_files(&base).map_err(explain)? {
        if let Some(session) = read_file(&file, key)? {
            session.save().map_err(Problem::Other)?;
            return Ok(session);
        }
    }
    Err(Problem::NotSignedIn)
}

fn explain(error: std::io::Error) -> Problem {
    match error.kind() {
        ErrorKind::PermissionDenied => Problem::NoAccess,
        ErrorKind::NotFound => Problem::Other("Brave'in verisi bulunamadı.".into()),
        _ => Problem::Other(format!("Brave'in verisi okunamadı: {error}")),
    }
}

/// Her Brave profilinin çerez dosyası; en son kullanılan profil önce.
fn cookie_files(base: &Path) -> std::io::Result<Vec<PathBuf>> {
    let state = fs::read(base.join("Local State")).ok();
    let state = state.and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok()).unwrap_or_default();
    let last = state["profile"]["last_used"].as_str().unwrap_or("Default").to_owned();
    let mut names = fs::read_dir(base)?
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name == "Default" || name.starts_with("Profile "))
        .collect::<Vec<_>>();
    names.sort_by_key(|name| (*name != last, name.clone()));
    let files = names.iter().flat_map(|name| ["Network/Cookies", "Cookies"].map(|end| base.join(name).join(end)));
    Ok(files.filter(|file| file.is_file()).collect())
}

/// Dosyada YouTube oturumu yoksa `None`; o durumda anahtar hiç istenmez.
fn read_file(file: &Path, key: impl FnOnce() -> Result<Key, String>) -> Result<Option<Session>, Problem> {
    File::open(file).map_err(explain)?; // izin yoksa SQLite nedenini söylemiyor
    // Brave açıkken dosyayı kilitli tutabiliyor; o zaman kilide bakmadan okunuyor.
    let (rows, hashed) = ["mode=ro", "mode=ro&immutable=1"]
        .into_iter()
        .find_map(|how| rows(file, how))
        .ok_or_else(|| Problem::Other("Brave'in çerez dosyası okunamadı. Birazdan yeniden dene.".into()))?;
    let has = |wanted: &str| rows.iter().any(|row| row[1] == wanted.as_bytes());
    if !has("LOGIN_INFO") || !(has("SAPISID") || has("__Secure-3PAPISID")) {
        return Ok(None);
    }
    let key = key().map_err(Problem::Other)?;
    let cookies = rows.iter().filter_map(|row| cookie(row, &key, hashed)).collect::<Vec<_>>();
    let session = Session::from_brave(&cookies);
    session.map(Some).ok_or_else(|| Problem::Other("Brave'deki oturumun şifresi çözülemedi.".into()))
}

/// Satırlar ve değerlerin başında site özeti olup olmadığı (dosyanın 24. sürümünden beri var).
fn rows(file: &Path, how: &str) -> Option<(Vec<Vec<Vec<u8>>>, bool)> {
    let db = Db::open(file, how)?;
    let version = db.rows("SELECT value FROM meta WHERE key = 'version'")?;
    let version = std::str::from_utf8(version.first()?.first()?).ok()?.parse::<u32>().ok()?;
    // Başka sitelerin içine gömülü YouTube'ların ayrı çerezleri oluyor; onlar bize gerekmez.
    let rows = db.rows(&format!("{QUERY} AND top_frame_site_key = ''")).or_else(|| db.rows(QUERY))?;
    Some((rows, version >= 24))
}

fn cookie(row: &[Vec<u8>], key: &Key, hashed: bool) -> Option<Cookie<'static>> {
    let text = |i: usize| String::from_utf8(row[i].clone()).ok();
    let (host, name) = (text(0)?, text(1)?);
    let value = if row[3].is_empty() { text(2)? } else { decrypt(&row[3], key, &host, hashed)? };
    let clean = |text: &str| !text.contains(char::is_control);
    if !clean(&name) || !clean(&value) {
        return None; // çerez dosyasının satırlarını bozar
    }
    let mut cookie = Cookie::build((name, value)).domain(host).path(text(4)?).secure(row[5] == b"1");
    let expires = text(6)?.parse::<i64>().ok()?;
    if expires > 0 {
        cookie = cookie.expires(OffsetDateTime::from_unix_timestamp(expires / 1_000_000 - EPOCH_GAP).ok()?);
    }
    Some(cookie.build())
}

fn decrypt(value: &[u8], key: &Key, host: &str, hashed: bool) -> Option<String> {
    let data = value.strip_prefix(b"v10")?;
    let mut plain = vec![0u8; data.len() + 16];
    let mut length = 0;
    let iv = [b' '; 16];
    // SAFETY: bütün dilimler çağrı boyunca yaşıyor, uzunlukları doğru veriliyor.
    let status = unsafe {
        CCCrypt(
            DECRYPT,
            AES,
            PKCS7,
            key.as_ptr().cast(),
            key.len(),
            iv.as_ptr().cast(),
            data.as_ptr().cast(),
            data.len(),
            plain.as_mut_ptr().cast(),
            plain.len(),
            &mut length,
        )
    };
    if status != 0 {
        return None;
    }
    plain.truncate(length);
    if hashed {
        // Özet tutmuyorsa anahtar yanlıştır ya da satır başka siteden taşınmıştır.
        let rest = plain.strip_prefix(Sha256::digest(host).as_slice())?;
        return String::from_utf8(rest.to_vec()).ok();
    }
    String::from_utf8(plain).ok()
}

/// Bir kez izin verilince Tını kapanana kadar bellekte durur; yoksa her yenilemede yeniden sorulur.
fn key() -> Result<Key, String> {
    static KEY: Mutex<Option<Key>> = Mutex::new(None);
    let mut known = KEY.lock().unwrap();
    if let Some(key) = *known {
        return Ok(key);
    }
    let key = derive(&password()?).ok_or("Brave'in anahtarı hazırlanamadı.")?;
    *known = Some(key);
    Ok(key)
}

fn password() -> Result<Vec<u8>, String> {
    let (name, account) = (CString::new(KEY_NAME).unwrap(), CString::new(KEY_ACCOUNT).unwrap());
    let mut out = [0u8; 256];
    let mut length = 0;
    // SAFETY: yazılar çağrı boyunca yaşıyor; köprü `out`a boyundan fazlasını yazmıyor.
    let status = unsafe {
        tini_macos_keychain_password(name.as_ptr(), account.as_ptr(), out.as_mut_ptr(), out.len(), &mut length)
    };
    match status {
        0 => Ok(out[..length].to_vec()),
        // errSecUserCanceled, errSecAuthFailed, errSecInteractionNotAllowed
        -128 | -25293 | -25308 => Err("İzin verilmediği için Brave ile giriş yapılmadı.".into()),
        -25300 => Err("Brave'in anahtarı Anahtar Zinciri'nde bulunamadı.".into()),
        code => Err(format!("Anahtar Zinciri açılamadı ({code}).")),
    }
}

/// Chromium'un macOS'ta kullandığı sabit değerler.
fn derive(password: &[u8]) -> Option<Key> {
    let salt = b"saltysalt";
    let mut key = Key::default();
    // SAFETY: `decrypt` ile aynı.
    let status = unsafe {
        CCKeyDerivationPBKDF(
            PBKDF2,
            password.as_ptr().cast(),
            password.len(),
            salt.as_ptr(),
            salt.len(),
            HMAC_SHA1,
            1003,
            key.as_mut_ptr(),
            key.len(),
        )
    };
    (status == 0).then_some(key)
}

const DECRYPT: u32 = 1;
const AES: u32 = 0;
const PKCS7: u32 = 1;
const PBKDF2: u32 = 2;
const HMAC_SHA1: u32 = 1;

// CommonCrypto (sistemin kendi kitaplığında) ve `macos/bridge.m`.
unsafe extern "C" {
    fn CCCrypt(
        operation: u32,
        algorithm: u32,
        options: u32,
        key: *const c_void,
        key_length: usize,
        iv: *const c_void,
        data: *const c_void,
        data_length: usize,
        out: *mut c_void,
        out_size: usize,
        out_length: *mut usize,
    ) -> i32;
    fn CCKeyDerivationPBKDF(
        algorithm: u32,
        password: *const c_char,
        password_length: usize,
        salt: *const u8,
        salt_length: usize,
        hash: u32,
        rounds: u32,
        key: *mut u8,
        key_length: usize,
    ) -> i32;
    fn tini_macos_ask_folder(path: *const c_char, message: *const c_char, button: *const c_char) -> i32;
    fn tini_macos_keychain_password(
        name: *const c_char,
        account: *const c_char,
        out: *mut u8,
        size: usize,
        length: *mut usize,
    ) -> i32;
}

const READ_ONLY_URI: c_int = 0x01 | 0x40;
const ROW: c_int = 100;
const DONE: c_int = 101;

#[link(name = "sqlite3")]
unsafe extern "C" {
    fn sqlite3_open_v2(name: *const c_char, db: *mut *mut c_void, flags: c_int, vfs: *const c_char) -> c_int;
    fn sqlite3_close(db: *mut c_void) -> c_int;
    fn sqlite3_prepare_v2(
        db: *mut c_void,
        sql: *const c_char,
        length: c_int,
        statement: *mut *mut c_void,
        rest: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_step(statement: *mut c_void) -> c_int;
    fn sqlite3_finalize(statement: *mut c_void) -> c_int;
    fn sqlite3_column_count(statement: *mut c_void) -> c_int;
    fn sqlite3_column_blob(statement: *mut c_void, column: c_int) -> *const c_void;
    fn sqlite3_column_bytes(statement: *mut c_void, column: c_int) -> c_int;
}

struct Db(*mut c_void);

impl Db {
    fn open(file: &Path, how: &str) -> Option<Self> {
        let path = file.to_str()?.bytes().map(|byte| match byte {
            b'/' | b'.' | b'-' | b'_' => char::from(byte).to_string(),
            byte if byte.is_ascii_alphanumeric() => char::from(byte).to_string(),
            byte => format!("%{byte:02X}"),
        });
        let address = CString::new(format!("file:{}?{how}", path.collect::<String>())).ok()?;
        let mut db = Self(null_mut());
        // SAFETY: adres çağrı boyunca yaşıyor; açılamasa bile `db` düşerken kapatılıyor.
        let status = unsafe { sqlite3_open_v2(address.as_ptr(), &mut db.0, READ_ONLY_URI, null()) };
        (status == 0).then_some(db)
    }

    /// Bütün hücreler bayt olarak; sayılar da yazı hâlinde gelir.
    fn rows(&self, sql: &str) -> Option<Vec<Vec<Vec<u8>>>> {
        let sql = CString::new(sql).ok()?;
        let mut statement = null_mut();
        let mut rows = Vec::new();
        // SAFETY: `statement` yalnızca hazırlanabildiyse yürütülüyor ve her yolda kapatılıyor.
        // Hücrenin baytları, sonraki adım onları geçersiz kılmadan kopyalanıyor.
        unsafe {
            if sqlite3_prepare_v2(self.0, sql.as_ptr(), -1, &mut statement, null_mut()) != 0 {
                return None;
            }
            let end = loop {
                match sqlite3_step(statement) {
                    ROW => rows.push((0..sqlite3_column_count(statement)).map(|i| cell(statement, i)).collect()),
                    end => break end,
                }
            };
            sqlite3_finalize(statement);
            (end == DONE).then_some(rows)
        }
    }
}

/// SAFETY: `statement` bir satırın üstünde durmalı.
unsafe fn cell(statement: *mut c_void, column: c_int) -> Vec<u8> {
    unsafe {
        let start = sqlite3_column_blob(statement, column).cast::<u8>();
        let length = sqlite3_column_bytes(statement, column) as usize;
        if start.is_null() { Vec::new() } else { std::slice::from_raw_parts(start, length).to_vec() }
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        // SAFETY: bizim açtığımız bağlantı; boşsa SQLite bir şey yapmıyor.
        unsafe { sqlite3_close(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Python'un `pbkdf2_hmac`i ve `openssl enc -aes-128-cbc` ile üretildi; değer "abc/def".
    const SEALED: &str = "763130df7b8fd4130e93ec92bb6185600a34e3b74dac38d7f9689e0abfac37f4c96805436c9311a34c1d841c6a69bba3c12c87";

    fn bytes(hex: &str) -> Vec<u8> {
        (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
    }

    fn test_key() -> Key {
        derive(b"deneme-parolasi").unwrap()
    }

    #[test]
    fn opens_what_chromium_seals() {
        assert_eq!(test_key().to_vec(), bytes("d221018b9582b587d9c3057b193e51aa"));
        let sealed = bytes(SEALED);
        assert_eq!(decrypt(&sealed, &test_key(), ".youtube.com", true).as_deref(), Some("abc/def"));
        assert_eq!(decrypt(&sealed, &test_key(), ".kotu.example", true), None, "başka sitenin satırı");
        assert_eq!(decrypt(&sealed, &[7; 16], ".youtube.com", true), None, "yanlış anahtar");
        assert_eq!(decrypt(b"v11abc", &test_key(), ".youtube.com", true), None);
    }

    /// `rows`: site, ad, gömüldüğü site. Değerlerin hepsi `SEALED`.
    fn profile(folder: &Path, rows: &[(&str, &str, &str)]) {
        fs::create_dir_all(folder).unwrap();
        let mut sql = "CREATE TABLE meta(key TEXT, value TEXT); INSERT INTO meta VALUES('version', '24');\
            CREATE TABLE cookies(host_key TEXT, top_frame_site_key TEXT, name TEXT, value TEXT,\
            encrypted_value BLOB, path TEXT, is_secure INTEGER, expires_utc INTEGER);"
            .to_owned();
        for (host, name, top) in rows {
            sql += &format!(
                "INSERT INTO cookies VALUES('{host}','{top}','{name}','',X'{SEALED}','/',1,13444473600000000);"
            );
        }
        let made = Command::new("/usr/bin/sqlite3").arg(folder.join("Cookies")).arg(sql).status().unwrap();
        assert!(made.success());
    }

    #[test]
    fn takes_only_youtube_from_the_right_profile() {
        let base = std::env::temp_dir().join(format!("tini brave Şığ {}", std::process::id()));
        profile(&base.join("Default"), &[(".youtube.com", "PREF", ""), (".google.com", "SAPISID", "")]);
        profile(
            &base.join("Profile 2"),
            &[
                (".youtube.com", "SAPISID", ""),
                (".youtube.com", "LOGIN_INFO", ""),
                (".youtube.com", "GOMULU", "https://baska.example"),
                (".banka.example", "GIZLI", ""),
            ],
        );
        fs::write(base.join("Local State"), r#"{"profile":{"last_used":"Profile 2"}}"#).unwrap();

        let files = cookie_files(&base).unwrap();
        assert_eq!(files, [base.join("Profile 2/Cookies"), base.join("Default/Cookies")]);

        let session = read_file(&files[0], || Ok(test_key())).unwrap().unwrap();
        assert!(session.is_from_brave());
        let mut pairs = session.cookie_header().split("; ").map(str::to_owned).collect::<Vec<_>>();
        pairs.sort();
        assert_eq!(pairs, ["LOGIN_INFO=abc/def", "SAPISID=abc/def"]);

        // Giriş yoksa Mac şifresi boşuna sorulmamalı.
        let none = read_file(&files[1], || panic!("anahtar istendi")).unwrap();
        assert!(none.is_none());
        let refused = read_file(&files[0], || Err("hayır".into())).err();
        assert_eq!(refused, Some(Problem::Other("hayır".into())));
        assert!(read_file(&files[0], || Ok([7; 16])).is_err(), "yanlış anahtarla oturum açıldı");

        // macOS klasörü kapattıysa bu, "giriş yok"tan ayırt edilmeli.
        use std::os::unix::fs::PermissionsExt;
        let lock = |mode| fs::set_permissions(&base, fs::Permissions::from_mode(mode)).unwrap();
        lock(0o000);
        let closed = cookie_files(&base).map_err(explain);
        lock(0o700);
        assert_eq!(closed, Err(Problem::NoAccess));
        fs::remove_dir_all(base).unwrap();
    }
}
