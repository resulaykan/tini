//! Şarkıyı parça parça indirirken aynı anda okunabilen geçici dosya.
//!
//! Bir thread baştan sona indirir, çözücü de aynı veriyi okur. Çözücü henüz inmemiş
//! bir yere gelirse `Condvar` üzerinde uyur, yeni veri gelince uyanır.
//!
//! Veri RAM'de değil diskte durur (256 kbps'de şarkı başına 8-12 MB). Dosya "kapanınca
//! sil" bayrağıyla açılır; uygulama çökse bile Windows onu temizler.

use std::collections::HashSet;
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::ops::Range;
#[cfg(unix)]
use std::os::unix::fs::FileExt;
#[cfg(windows)]
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use symphonia::core::io::MediaSource;
use ureq::Body;
use ureq::http::Response;

use crate::resolver::StreamInfo;

/// YouTube tek seferde tüm dosyayı isteyenleri yavaşlatıyor, o yüzden dilim dilim istiyoruz.
const CHUNK: u64 = 1024 * 1024;
/// Tıklanmadan önce hazırlanan şarkının bu kadarı iner: 256 kbps'de ~10 saniye.
const HEAD: u64 = 320 * 1024;
const MAX_RETRIES: u32 = 4;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// İlk sunucu bu kadar sürede yanıt vermezse yedeği de yarışa sok.
const HEAD_START: Duration = Duration::from_millis(300);

/// Yarışı kaybeden ya da bağlanamadığımız sunucular. Bütün şarkılar paylaşır.
///
/// Örnek: GoodbyeDPI `--set-ttl` ile çalışırken internet sağlayıcının içindeki
/// YouTube sunucularıyla TLS kurulamıyor, ama uzaktaki yedekler sorunsuz.
static AVOID: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

enum Failure {
    /// Sunucuya ulaştık ama vermedi (403 gibi). Tekrar tekrar sormak işe yaramaz.
    Refused(u16),
    Other(String),
}

impl From<String> for Failure {
    fn from(reason: String) -> Self {
        Self::Other(reason)
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(code) => write!(f, "sunucu reddetti ({code})"),
            Self::Other(reason) => f.write_str(reason),
        }
    }
}

#[derive(Default)]
struct State {
    /// Dosyanın başından itibaren kaç bayt hazır.
    len: u64,
    total: Option<u64>,
    error: Option<String>,
    /// Hata, sunucunun adresi kabul etmemesiyse.
    refused: bool,
    cancelled: bool,
    /// Şimdilik buraya kadar indir, sonra bekle. `None`: sonuna kadar.
    limit: Option<u64>,
}

pub struct Download {
    /// Şarkının bilinen ses yüksekliği, LUFS.
    pub loudness: Option<f32>,
    file: File,
    state: Mutex<State>,
    changed: Condvar,
}

impl Download {
    pub fn start(agent: ureq::Agent, info: StreamInfo) -> Result<Arc<Self>, String> {
        let download = Self::start_head(agent, info)?;
        download.resume();
        Ok(download)
    }

    /// Yalnızca başını indirir; `resume` denince kaldığı yerden devam eder.
    pub fn start_head(agent: ureq::Agent, info: StreamInfo) -> Result<Arc<Self>, String> {
        let download = Arc::new(Self { loudness: info.loudness, ..Self::empty()? });
        download.lock().limit = Some(HEAD);
        let worker = download.clone();
        thread::spawn(move || worker.run(&agent, info, StreamInfo::spare));
        Ok(download)
    }

    fn empty() -> Result<Self, String> {
        static NUMBER: AtomicU64 = AtomicU64::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("tini-{}-{number}.m4a", std::process::id());
        let file = temp_file(&std::env::temp_dir().join(name))
            .map_err(|e| format!("Geçici dosya açılamadı: {e}"))?;
        Ok(Self { loudness: None, file, state: Mutex::default(), changed: Condvar::new() })
    }

    pub fn resume(&self) {
        self.lock().limit = None;
        self.changed.notify_all();
    }

    /// İndirmeyi durdurur ve bekleyen okuyucuyu uyandırır.
    pub fn cancel(&self) {
        self.lock().cancelled = true;
        self.changed.notify_all();
    }

    /// 0.0 ile 1.0 arasında, ne kadarının indiği.
    pub fn progress(&self) -> f32 {
        let state = self.lock();
        match state.total {
            Some(total) if total > 0 => state.len as f32 / total as f32,
            _ => 0.0,
        }
    }

    /// Birkaç saniyelik başı (kısaysa tamamı) indi mi?
    pub fn has_head(&self) -> bool {
        let state = self.lock();
        !state.cancelled && state.total.is_some_and(|total| state.len >= total.min(HEAD))
    }

    pub fn error(&self) -> Option<String> {
        self.lock().error.clone()
    }

    pub fn refused(&self) -> bool {
        self.lock().refused
    }

    pub fn reader(self: &Arc<Self>) -> Reader {
        Reader { download: self.clone(), pos: 0 }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// `spare`: adres yarıda reddedilirse aynı dosyanın başka adresi. Dinleyen o sırada inmiş
    /// olan başını dinliyor; yenisi o bitmeden gelirse hiçbir şey fark etmez. Hiç inmediyse
    /// sıradaki yolu `App` seçiyor: hazırlanan her şarkı için yt-dlp açılmasın.
    fn run(
        &self,
        agent: &ureq::Agent,
        mut info: StreamInfo,
        spare: impl Fn(&StreamInfo) -> Option<StreamInfo>,
    ) {
        let mut failures = 0;
        loop {
            let mut state = self.lock();
            while !state.cancelled && state.limit.is_some_and(|limit| state.len >= limit) {
                state = self.changed.wait(state).unwrap();
            }
            if state.cancelled || state.total.is_some_and(|total| state.len >= total) {
                return;
            }
            let start = state.len;
            let end = state.limit.unwrap_or(start + CHUNK);
            drop(state);

            let result = self.fetch(agent, &info, start..end);
            // Yarıda kopsa bile inen kısım duruyor; kaldığımız yerden devam ederiz.
            if self.lock().len > start {
                failures = 0;
                if result.is_ok() {
                    continue;
                }
            }
            let refused = matches!(result, Err(Failure::Refused(_)));
            if refused && info.may_not_be_open_yet() {
                thread::sleep(Duration::from_millis(250));
                continue;
            }
            failures += 1;
            if failures > if refused { 1 } else { MAX_RETRIES } {
                if refused && start > 0 && let Some(other) = spare(&info) {
                    (info, failures) = (other, 0);
                    continue;
                }
                let empty = || Failure::Other("sunucu boş yanıt verdi".into());
                let reason = result.err().unwrap_or_else(empty);
                let mut state = self.lock();
                state.error = Some(format!("Şarkı indirilemedi: {reason}"));
                state.refused = refused;
                self.changed.notify_all();
                return;
            }
            thread::sleep(Duration::from_millis(250 << failures));
        }
    }

    fn fetch(
        &self,
        agent: &ureq::Agent,
        info: &StreamInfo,
        range: Range<u64>,
    ) -> Result<(), Failure> {
        let mut at = range.start;
        let response = race(agent, &info.urls, &info.user_agent, Some(range))?;
        let total = response
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok())
            .and_then(parse_total)
            .ok_or_else(|| "sunucu parçalı indirmeyi desteklemiyor".to_owned())?;
        if *self.lock().total.get_or_insert(total) != total {
            return Err(Failure::Other("sunucu başka bir dosya verdi".into()));
        }

        let mut body = response.into_body().into_reader();
        let mut buf = [0u8; 32 * 1024];
        loop {
            let n = body.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 || self.lock().cancelled {
                return Ok(());
            }
            self.append(&buf[..n], &mut at)?;
        }
    }

    fn append(&self, bytes: &[u8], at: &mut u64) -> Result<(), String> {
        let mut rest = bytes;
        while !rest.is_empty() {
            let n = write_at(&self.file, rest, *at).map_err(|e| format!("diske yazılamadı: {e}"))?;
            rest = &rest[n..];
            *at += n as u64;
        }
        // Önce dosyaya yazdık, sonra uzunluğu ilan ediyoruz: okuyucu eksik veri görmez.
        self.lock().len = *at;
        self.changed.notify_all();
        Ok(())
    }
}

fn write_at(file: &File, bytes: &[u8], offset: u64) -> io::Result<usize> {
    #[cfg(windows)]
    {
        file.seek_write(bytes, offset)
    }
    #[cfg(unix)]
    {
        file.write_at(bytes, offset)
    }
}

fn read_at(file: &File, out: &mut [u8], offset: u64) -> io::Result<usize> {
    #[cfg(windows)]
    {
        file.seek_read(out, offset)
    }
    #[cfg(unix)]
    {
        file.read_at(out, offset)
    }
}

fn temp_file(path: &Path) -> io::Result<File> {
    #[cfg(windows)]
    {
        const ATTRIBUTE_TEMPORARY: u32 = 0x100; // mümkünse diske hiç yazma, önbellekte tut
        const DELETE_ON_CLOSE: u32 = 0x0400_0000;
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .share_mode(0)
            .attributes(ATTRIBUTE_TEMPORARY)
            .custom_flags(DELETE_ON_CLOSE)
            .open(path)
    }
    #[cfg(unix)]
    {
        let file = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(path)?;
        // Unix'te açık dosyayı hemen unlink edince süreç çökse bile çekirdek dosyayı siler.
        let _ = std::fs::remove_file(path);
        Ok(file)
    }
}

/// Aynı parçayı sunuculardan kısa arayla ister, ilk yanıt vereni kullanır.
fn race(
    agent: &ureq::Agent,
    urls: &[String],
    user_agent: &str,
    range: Option<Range<u64>>,
) -> Result<Response<Body>, Failure> {
    let range = range.map(|range| format!("bytes={}-{}", range.start, range.end - 1));
    let mut candidates = {
        let avoid = AVOID.lock().unwrap();
        let good = urls.iter().filter(|url| !avoid.contains(host(url)));
        let good = good.cloned().collect::<Vec<_>>();
        if good.is_empty() { urls.to_vec() } else { good }.into_iter()
    };
    let (tx, rx) = mpsc::channel();
    let mut running = Vec::new();
    let mut error = Failure::Other("adres yok".into());
    loop {
        if let Some(url) = candidates.next() {
            running.push(url.clone());
            let (agent, tx, user_agent) = (agent.clone(), tx.clone(), user_agent.to_owned());
            let range = range.clone();
            thread::spawn(move || {
                let request = agent
                    .get(&url)
                    .config()
                    .timeout_connect(Some(CONNECT_TIMEOUT))
                    .build()
                    .header("User-Agent", user_agent);
                let request = match range {
                    Some(range) => request.header("Range", range),
                    None => request,
                };
                let _ = tx.send((url, request.call()));
            });
        } else if running.is_empty() {
            return Err(error);
        }

        let wait = if candidates.len() > 0 { HEAD_START } else { Duration::from_secs(30) };
        match rx.recv_timeout(wait) {
            Ok((winner, Ok(response))) => {
                running.retain(|url| *url != winner);
                let slower = running.iter().map(|url| host(url).to_owned());
                AVOID.lock().unwrap().extend(slower);
                return Ok(response);
            }
            Ok((url, Err(e))) => {
                running.retain(|other| *other != url);
                error = match e {
                    ureq::Error::StatusCode(code) => Failure::Refused(code),
                    e => {
                        AVOID.lock().unwrap().insert(host(&url).to_owned());
                        Failure::Other(e.to_string())
                    }
                };
            }
            Err(RecvTimeoutError::Timeout) if candidates.len() > 0 => {}
            Err(_) => return Err(Failure::Other("sunucular yanıt vermiyor".into())),
        }
    }
}

/// Küçük bir dosyayı (klibin bir parçasını) olduğu gibi belleğe indirir.
#[cfg(windows)]
pub fn piece(
    agent: &ureq::Agent,
    urls: &[String],
    user_agent: &str,
    range: Option<Range<u64>>,
) -> Result<Vec<u8>, String> {
    let response = race(agent, urls, user_agent, range).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    response.into_body().into_reader().read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes)
}

fn host(url: &str) -> &str {
    url.split('/').nth(2).unwrap_or(url)
}

/// "bytes 0-1048575/5983881" -> 5983881
fn parse_total(content_range: &str) -> Option<u64> {
    content_range.rsplit('/').next()?.parse().ok()
}

pub struct Reader {
    download: Arc<Download>,
    pos: u64,
}

impl Reader {
    /// Koşul sağlanana kadar bekler; iptal ya da hata olursa çıkar.
    fn wait_for<T>(&self, ready: impl Fn(&State) -> Option<T>) -> io::Result<T> {
        let mut state = self.download.lock();
        loop {
            if state.cancelled {
                return Err(io::Error::other("iptal edildi"));
            }
            if let Some(value) = ready(&state) {
                return Ok(value);
            }
            if let Some(e) = &state.error {
                return Err(io::Error::other(e.clone()));
            }
            state = self.download.changed.wait(state).unwrap();
        }
    }
}

impl Read for Reader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let pos = self.pos;
        let ready = self.wait_for(|s| {
            let at_end = s.total.is_some_and(|total| pos >= total);
            (at_end || s.len > pos).then_some(s.len.saturating_sub(pos))
        })?;
        let n = out.len().min(usize::try_from(ready).unwrap_or(usize::MAX));
        if n == 0 {
            return Ok(0);
        }
        let n = read_at(&self.download.file, &mut out[..n], pos)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for Reader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
            SeekFrom::End(d) => self.wait_for(|s| s.total)?.checked_add_signed(d),
        };
        self.pos = target.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.pos)
    }
}

impl MediaSource for Reader {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        self.wait_for(|s| s.total).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn download(total: u64, bytes: &[u8]) -> Arc<Download> {
        let download = Download::empty().unwrap();
        download.lock().total = Some(total);
        download.append(bytes, &mut 0).unwrap();
        Arc::new(download)
    }

    #[test]
    fn reader_waits_for_missing_data() {
        let download = download(6, b"abc");
        let writer = download.clone();
        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            writer.append(b"def", &mut 3).unwrap();
        });

        let mut all = Vec::new();
        download.reader().read_to_end(&mut all).unwrap();
        handle.join().unwrap();
        assert_eq!(all, b"abcdef");
    }

    #[test]
    fn cancel_wakes_a_blocked_reader() {
        let download = download(6, b"");
        let mut reader = download.reader();
        let handle = thread::spawn(move || reader.read(&mut [0; 4]).is_err());
        thread::sleep(Duration::from_millis(30));
        download.cancel();
        assert!(handle.join().unwrap());
    }

    #[test]
    fn seeks_from_every_origin() {
        let mut reader = download(6, b"abcdef").reader();
        assert_eq!(reader.seek(SeekFrom::End(-2)).unwrap(), 4);
        assert_eq!(reader.seek(SeekFrom::Current(-3)).unwrap(), 1);
        assert!(reader.seek(SeekFrom::Current(-5)).is_err());
        let mut two = [0; 2];
        reader.read_exact(&mut two).unwrap();
        assert_eq!(&two, b"bc");
    }

    /// Şarkının `gives` baytına kadarını verip gerisini reddeden sunucu.
    fn server(song: Vec<u8>, gives: usize) -> String {
        use std::io::{BufRead, BufReader, Write};
        let door = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/", door.local_addr().unwrap());
        thread::spawn(move || {
            for guest in door.incoming() {
                let mut guest = guest.unwrap();
                let lines = BufReader::new(guest.try_clone().unwrap()).lines().map_while(Result::ok);
                let lines = lines.take_while(|line| !line.is_empty()).collect::<Vec<_>>();
                let range = lines.iter().find_map(|line| line.split_once("bytes=")).unwrap().1;
                let (from, to) = range.split_once('-').unwrap();
                let from = from.parse::<usize>().unwrap();
                let to = (to.parse::<usize>().unwrap() + 1).min(song.len());
                let head = if from >= gives {
                    "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
                } else {
                    let (length, total, last) = (to - from, song.len(), to - 1);
                    format!(
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{last}/{total}\r\n\
                         Content-Length: {length}\r\nConnection: close\r\n\r\n"
                    )
                };
                guest.write_all(head.as_bytes()).unwrap();
                if from < gives {
                    guest.write_all(&song[from..to]).unwrap();
                }
            }
        });
        address
    }

    #[test]
    fn a_refused_song_goes_on_from_the_spare() {
        let song = (0..HEAD as usize * 4).map(|i| (i / 7) as u8).collect::<Vec<_>>();
        let stingy = StreamInfo::local(&server(song.clone(), HEAD as usize));
        let whole = StreamInfo::local(&server(song.clone(), usize::MAX));
        let agent = crate::http_agent();
        let read = |spare: Option<StreamInfo>| {
            let download = Arc::new(Download::empty().unwrap());
            let (worker, agent, stingy) = (download.clone(), agent.clone(), stingy.clone());
            download.lock().limit = Some(HEAD);
            thread::spawn(move || worker.run(&agent, stingy, |_| spare.clone()));
            while !download.has_head() {
                thread::sleep(Duration::from_millis(5));
            }
            download.resume();
            let mut all = Vec::new();
            let outcome = download.reader().read_to_end(&mut all);
            (outcome.is_ok(), all, download.refused())
        };
        let (whole_read, all, refused) = read(Some(whole));
        assert!(whole_read && all == song && !refused, "yedekten sürmeliydi");
        let (whole_read, all, refused) = read(None);
        assert!(!whole_read && refused, "yedeksiz hata vermeli");
        assert!(song.starts_with(&all));

        let closed = StreamInfo::local(&server(song, 0));
        let download = Download::empty().unwrap();
        download.run(&agent, closed, |_| panic!("başı bile gelmediyse yedek aranmaz"));
        assert!(download.refused());
    }

    #[test]
    fn temporary_file_disappears() {
        let path = std::env::temp_dir().join(format!("tini-deneme-{}", std::process::id()));
        let file = temp_file(&path).unwrap();
        write_at(&file, b"abc", 0).unwrap();
        #[cfg(windows)]
        assert!(path.exists());
        drop(file);
        assert!(!path.exists());
    }

    #[test]
    fn host_of_url() {
        assert_eq!(host("https://a.googlevideo.com/v?x=/y"), "a.googlevideo.com");
    }

    #[test]
    fn content_range_total() {
        assert_eq!(parse_total("bytes 0-1048575/5983881"), Some(5983881));
        assert_eq!(parse_total("bytes 0-10/*"), None);
    }
}
