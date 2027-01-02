//! Bir şarkının gerçek ses adresini bulur.
//!
//! 256 kbps için iki yol var. Kendi isteğimiz yarım saniye sürüyor ama Premium girişi ve
//! hazır bir `solver` istiyor; o olmazsa yt-dlp'ye girişle soruyoruz (~4 sn).
//!
//! 128 kbps herkese açık. Onu da önce kendimiz soruyoruz (~0,1 sn, hiçbir program
//! gerekmiyor), olmazsa yt-dlp'ye girişsiz (~10 sn).
//!
//! YouTube bu adresleri korumak için kullandığı JavaScript'i sık sık değiştiriyor.
//! O yarışı kendimiz koşmak yerine yt-dlp'ye bırakıyoruz: bir şey bozulursa yt-dlp'yi
//! güncellemek yeter (`repair`), uygulamayı yeniden derlemek gerekmez.
//!
//! İki kopya kullanıyoruz. Tını'nın klasöründeki açılmış hâli 1,5 saniye daha hızlı
//! başlıyor, onu `repair` yeniliyor; o iş görmezse winget'inkine geçiyoruz.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::api::Client;
use crate::repair::{self, Tool};
use crate::session::{self, Session};
use crate::solver;

/// 141 = 256 kbps AAC (yalnızca Premium hesapla gelir), 140 = 128 kbps AAC. İlk bulunan alınır.
const FORMATS: [u32; 2] = [PREMIUM, 140];
const PREMIUM: u32 = 141;

const USER_AGENT: &str = "Mozilla/5.0";

/// `web_music`: yalnızca YouTube Music'e sor. Hem 256 kbps orada, hem ~2 saniye kazandırıyor.
const SIGNED_IN_ARGS: &str = "youtube:formats=missing_pot;player_client=web_music";

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Adresin nereden geldiği, denenme sırasıyla.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    /// Girişle, kendi isteğimizle.
    Direct,
    /// Girişle, yt-dlp'den.
    SignedIn,
    /// Girişsiz, kendi isteğimizle.
    Guest,
    /// Girişsiz, yt-dlp'den.
    Anonymous,
}

impl Source {
    /// Bu yolun adresi çalışmadıysa sırada ne var?
    pub fn next(self) -> Option<Self> {
        match self {
            Self::Direct => Some(Self::SignedIn),
            Self::SignedIn => Some(Self::Guest),
            Self::Guest => Some(Self::Anonymous),
            Self::Anonymous => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct StreamInfo {
    pub source: Source,
    /// Hangi şarkı; yalnızca başka yoldan yeniden sorulabilecekse.
    song: Option<String>,
    /// Aynı dosyayı veren sunucular, tercih sırasıyla.
    pub urls: Vec<String>,
    pub user_agent: String,
    pub kbps: Option<u32>,
    /// yt-dlp'nin girişsiz adresleri birkaç saniye sonra açılıyor; en geç bu ana kadar.
    opens: Option<u64>,
    expires: Option<u64>,
    /// Şarkının uzunluğu.
    pub seconds: Option<u32>,
    /// YouTube'un ölçtüğü ses yüksekliği, LUFS.
    pub loudness: Option<f32>,
    /// Bu hesaba bu şarkının 256 kbps'i sunuldu mu? Kullanıcıların yüklediği remix ve
    /// cover'ların 256'sı kimseye verilmiyor. Yedek yollarda bilinmiyor.
    pub has_high: Option<bool>,
}

impl StreamInfo {
    fn new(
        source: Source,
        url: String,
        user_agent: String,
        kbps: Option<u32>,
        opens: Option<u64>,
    ) -> Result<Self, String> {
        if !url.starts_with("https://") {
            return Err("beklenmeyen adres".into());
        }
        let expires = parameter(&url, "expire").and_then(|v| v.parse().ok());
        let seconds = parameter(&url, "dur").and_then(|v| v.parse::<f64>().ok());
        let seconds = seconds.map(|s| s.round() as u32);
        let fallback = fallback_url(&url);
        let urls = std::iter::once(url).chain(fallback).collect();
        let (song, loudness, has_high) = (None, None, None);
        Ok(Self { source, song, urls, user_agent, kbps, opens, expires, seconds, loudness, has_high })
    }

    /// YouTube girişsiz adresimizle bazen şarkının yalnızca başını verip gerisini reddediyor.
    /// Aynı dosyayı yt-dlp'nin adresiyle sürdürebiliriz; bulması 5-10 saniye.
    pub fn spare(&self) -> Option<Self> {
        let song = self.song.as_deref()?;
        repair::wait_for_setup();
        ask_yt_dlp(song, None, &FORMATS[1..]).ok()
    }

    #[cfg(test)]
    pub fn local(url: &str) -> Self {
        let info = Self::new(Source::Guest, "https://x".into(), USER_AGENT.into(), None, None);
        Self { urls: vec![url.to_owned()], ..info.unwrap() }
    }

    /// Adresler birkaç saat geçerli. Bitmesine az kalmışsa bayat sayıyoruz.
    pub fn is_fresh(&self) -> bool {
        self.expires.is_none_or(|at| at > unix_time() + 15 * 60)
    }

    /// Sunucu şimdi reddediyorsa sebebi adresin henüz açılmamış olması mı?
    pub fn may_not_be_open_yet(&self) -> bool {
        self.opens.is_some_and(|at| unix_time() <= at)
    }
}

fn unix_time() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// YouTube bu bağlantıdan gelen girişsiz istekleri robot sanıp giriş mi istiyor?
pub fn is_robot_check(error: &str) -> bool {
    error.contains("not a bot")
}

/// `from` yolundan başlayıp gerekirse yavaşlara doğru iner. Birkaç saniye sürebilir;
/// arayüz thread'inden çağırma.
pub fn resolve(video_id: &str, client: &Client, from: Source) -> Result<StreamInfo, String> {
    if let Some(session) = client.login.current().filter(|_| from < Source::Guest) {
        if from == Source::Direct
            && let Ok(info) = ask_directly(video_id, client)
        {
            return Ok(info);
        }
        // yt-dlp'yi beklemeye yalnızca 256 kbps değer, o da kuruluysa.
        if client.high_quality
            && !repair::is_setting_up()
            && let Ok(info) = ask_yt_dlp(video_id, Some(&session), &FORMATS)
        {
            return Ok(info);
        }
    }
    if from < Source::Anonymous {
        match ask_as_guest(video_id, client) {
            Err(e) if !is_robot_check(&e) => {}
            // Robot sandıysa yt-dlp de aynı yanıtı alır; üstelemeyelim.
            outcome => return outcome,
        }
    }
    // Eksik programlar kuruluyorsa şarkı bitince kendiliğinden başlasın.
    repair::wait_for_setup();
    ask_yt_dlp(video_id, None, &FORMATS[1..])
}

fn formats(client: &Client) -> &'static [u32] {
    if client.high_quality { &FORMATS } else { &FORMATS[1..] }
}

fn ask_directly(video_id: &str, client: &Client) -> Result<StreamInfo, String> {
    let solver = solver::ready().ok_or("çözücü hazır değil")?;
    let running = solver.start()?;
    let page = client.player(video_id, solver.timestamp).map_err(|e| e.to_string())?;
    let format = best_format(&page, formats(client)).ok_or("uygun ses biçimi yok")?;

    let cipher = format["signatureCipher"].as_str().unwrap_or_default();
    let field = |name: &str| {
        cipher.split('&').find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
    };
    let mut url = match field("url") {
        Some(url) => percent_decode(url),
        None => format["url"].as_str().ok_or("adres yok")?.to_owned(),
    };
    let signature = field("s").map(percent_decode);
    let n = parameter(&url, "n").map(str::to_owned);
    let solved = running.solve(n.as_deref(), signature.as_deref())?;
    if let (Some(old), Some(new)) = (n, solved.n) {
        url = url.replacen(&format!("&n={old}"), &format!("&n={new}"), 1);
    }
    if let Some(signature) = solved.signature {
        let name = field("sp").unwrap_or("sig");
        url += &format!("&{name}={}", percent_encode(&signature));
    }
    let has_high = Some(best_format(&page, &[PREMIUM]).is_some());
    let info = describe(Source::Direct, format, url)?;
    Ok(StreamInfo { loudness: loudness(&page, format), has_high, ..info })
}

/// Giriş, yt-dlp ve Node istemeyen yol.
fn ask_as_guest(video_id: &str, client: &Client) -> Result<StreamInfo, String> {
    let page = client.guest_player(video_id).map_err(|e| e.to_string())?;
    let format = guest_format(&page, video_id)?;
    let url = format["url"].as_str().ok_or("adres yok")?.to_owned();
    // Burada olduğu gibi yazıyor, site için gelen yanıttaki gibi farkı değil.
    let loudness = page.pointer("/playerConfig/audioConfig/trackAbsoluteLoudnessLkfs");
    let loudness = loudness.and_then(Value::as_f64).map(|lufs| lufs as f32);
    let song = Some(video_id.to_owned());
    Ok(StreamInfo { song, loudness, ..describe(Source::Guest, format, url)? })
}

fn guest_format<'a>(page: &'a Value, video_id: &str) -> Result<&'a Value, String> {
    if page.pointer("/playabilityStatus/status").and_then(Value::as_str) != Some("OK") {
        let reason = page.pointer("/playabilityStatus/reason").and_then(Value::as_str);
        return Err(reason.unwrap_or("YouTube şarkıyı vermedi").to_owned());
    }
    // Vermek istemediğinde "bu uygulamada açılmıyor" diyen başka bir video gönderebiliyor.
    if page.pointer("/videoDetails/videoId").and_then(Value::as_str) != Some(video_id) {
        return Err("YouTube başka bir şarkı gönderdi".into());
    }
    best_format(page, &FORMATS[1..]).ok_or_else(|| "uygun ses biçimi yok".into())
}

fn describe(source: Source, format: &Value, url: String) -> Result<StreamInfo, String> {
    let kbps = format["averageBitrate"].as_u64().map(|bits| (bits as f64 / 1000.0).round() as u32);
    StreamInfo::new(source, url, USER_AGENT.into(), kbps, None)
}

/// Hesap Premium mu? Menülerde böyle bir satır yok; 256 kbps'i olduğunu bildiğimiz resmi
/// bir şarkıda bize de verip vermediğine bakıyoruz. Anlaşılamadıysa `None`.
pub fn has_premium(client: &Client) -> Option<bool> {
    const SONG: &str = "4D7u5KF7SP8";
    // Zaman damgası olmayan isteğe YouTube hiç ses göndermiyor.
    let page = client.player(SONG, solver::ready()?.timestamp).ok()?;
    best_format(&page, &FORMATS)?;
    Some(best_format(&page, &[PREMIUM]).is_some())
}

/// YouTube Music ses yüksekliğini -7 LUFS'tan ne kadar uzak olduğuyla yazıyor
/// (`loudness` modülündeki deneme bunu gerçek şarkılarla ölçüyor).
fn loudness(page: &Value, format: &Value) -> Option<f32> {
    const REFERENCE: f32 = -7.0;
    let whole = page.pointer("/playerConfig/audioConfig/loudnessDb").and_then(Value::as_f64);
    format["loudnessDb"].as_f64().or(whole).map(|db| db as f32 + REFERENCE)
}

fn best_format<'a>(page: &'a Value, wanted: &[u32]) -> Option<&'a Value> {
    let formats = page.pointer("/streamingData/adaptiveFormats")?.as_array()?;
    wanted.iter().find_map(|itag| formats.iter().find(|format| format["itag"] == *itag))
}

fn ask_yt_dlp(
    video_id: &str,
    session: Option<&Session>,
    formats: &[u32],
) -> Result<StreamInfo, String> {
    /// En son iş gören kopya; bozuk olanı her şarkıda yeniden denemeyelim.
    static WORKING: AtomicUsize = AtomicUsize::new(0);
    let copies = yt_dlp_copies();
    let first = WORKING.load(Ordering::Relaxed);
    let mut error = "yt-dlp bulunamadı. Ayarlar → Uygulama'dan kurabilirsin".to_owned();
    for turn in 0..copies.len() {
        let at = (first + turn) % copies.len();
        match run_yt_dlp(&copies[at], video_id, session, formats) {
            Ok(info) => {
                WORKING.store(at, Ordering::Relaxed);
                return Ok(info);
            }
            // Öbür kopya da aynı yanıtı alır; boşuna istek atmayalım.
            Err(e) if is_robot_check(&e) => return Err(e),
            Err(e) => error = e,
        }
    }
    Err(error)
}

fn run_yt_dlp(
    exe: &Path,
    video_id: &str,
    session: Option<&Session>,
    formats: &[u32],
) -> Result<StreamInfo, String> {
    let formats = formats.iter().map(u32::to_string).collect::<Vec<_>>().join("/");
    let cookies = session
        .map(Session::cookie_file)
        .transpose()
        .map_err(|e| format!("Çerez dosyası yazılamadı: {e}"))?;

    let node = Tool::Node
        .own(&session::data_dir())
        .or_else(|| Tool::Node.on_path());
    let node = node.map_or_else(|| "node".into(), |exe| format!("node:{}", exe.display()));
    let mut command = Command::new(exe);
    command
        .args(["--ignore-config", "--no-playlist", "--no-warnings"])
        .args(["--socket-timeout", "15"])
        .args(["--js-runtimes", &node])
        .args(["-f", &formats])
        .args(["--print", "%(url)s\t%(http_headers.User-Agent)s\t%(abr,tbr)s\t%(available_at)s"])
        .arg(format!("https://music.youtube.com/watch?v={video_id}"));

    if let Some(file) = &cookies {
        command.arg("--cookies").arg(file.path());
        // yt-dlp bazı Premium hesapları tanıyamıyor ve 256 kbps'i "ek doğrulama gerekebilir"
        // diye listeden atıyor. Atmasın; vermek istemezse YouTube zaten reddeder, o zaman
        // `App` girişsiz adrese döner.
        command.args(["--extractor-args", SIGNED_IN_ARGS]);
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let output = {
        let _reading = repair::IN_USE.read().unwrap_or_else(|e| e.into_inner());
        command.output().map_err(|e| format!("yt-dlp çalıştırılamadı: {e}"))?
    };

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let reason = stderr.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("bilinmeyen hata");
        return Err(reason.trim_start_matches("ERROR: ").to_owned());
    }
    let source = if session.is_some() { Source::SignedIn } else { Source::Anonymous };
    parse_output(source, &String::from_utf8_lossy(&output.stdout))
        .ok_or_else(|| "yt-dlp beklenmeyen bir çıktı verdi".to_owned())
}

fn parse_output(source: Source, stdout: &str) -> Option<StreamInfo> {
    let mut fields = stdout.lines().next()?.split('\t');
    let (url, user_agent) = (fields.next()?, fields.next()?);
    let kbps = fields.next().and_then(|v| v.trim().parse::<f32>().ok()).map(|v| v.round() as u32);
    let opens = fields.next().and_then(|v| v.trim().parse().ok());
    StreamInfo::new(source, url.to_owned(), user_agent.trim().to_owned(), kbps, opens).ok()
}

/// Adres satırındaki bir alan: `…&n=abc&…` -> "abc"
fn parameter<'a>(url: &'a str, name: &str) -> Option<&'a str> {
    url.split(['?', '&']).find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
}

fn percent_decode(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('%') {
        bytes.extend_from_slice(&rest.as_bytes()[..at]);
        match rest.get(at + 1..at + 3).and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
            Some(byte) => {
                bytes.push(byte);
                rest = &rest[at + 3..];
            }
            None => {
                bytes.push(b'%');
                rest = &rest[at + 1..];
            }
        }
    }
    bytes.extend_from_slice(rest.as_bytes());
    String::from_utf8_lossy(&bytes).into_owned()
}

fn percent_encode(text: &str) -> String {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte);
    let encode = |byte| if plain(byte) { char::from(byte).into() } else { format!("%{byte:02X}") };
    text.bytes().map(encode).collect()
}

/// YouTube her adreste yedek sunucuyu da bildirir: `mn=<asıl>,<yedek>` ve `fvip=<numara>`.
/// Sitenin kendi oynatıcısı da asıl sunucuya ulaşamayınca buna geçer. Kliplerin parçalarında
/// aynı bilgiler `/mn/<asıl>,<yedek>/…/fvip/<numara>/` diye yazıyor.
pub fn fallback_url(url: &str) -> Option<String> {
    let (_, path) = url.strip_prefix("https://")?.split_once('/')?;
    let part = |name: &str| {
        let mut parts = path.split('/').skip_while(|part| *part != name);
        parameter(url, name).or_else(|| parts.nth(1))
    };
    let nodes = part("mn")?;
    let (_, node) = nodes.split_once("%2C").or_else(|| nodes.split_once(','))?;
    let number = part("fvip")?;
    Some(format!("https://rr{number}---{node}.googlevideo.com/{path}"))
}

/// Bilgisayardaki yt-dlp'ler, hızlı olan başta.
///
/// winget PATH'i güncelliyor ama açık olan programlar bunu görmüyor;
/// o yüzden winget'in kurduğu klasöre de bakıyoruz.
pub fn yt_dlp_copies() -> Vec<PathBuf> {
    let from_winget = || {
        let root = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Microsoft/WinGet/Packages");
        std::fs::read_dir(root)
            .ok()?
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("yt-dlp.yt-dlp_"))
            .map(|e| e.path().join(Tool::YtDlp.exe()))
            .find(|exe| exe.is_file())
    };

    let own = Tool::YtDlp.own(&session::data_dir());
    own.into_iter().chain(Tool::YtDlp.on_path().or_else(from_winget)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_url_agent_and_expiry() {
        let url = "https://x.googlevideo.com/videoplayback?expire=99&id=1";
        let parse = |text: &str| parse_output(Source::Anonymous, text);
        let info = parse(&format!("{url}\tMozilla/5.0\t129.5\t42\r\n")).unwrap();
        assert_eq!(info.opens, Some(42));
        assert!(!info.may_not_be_open_yet());
        let info = parse(&format!("{url}\tMozilla/5.0\t129.5\tNA\r\n")).unwrap();
        assert_eq!(info.opens, None);
        assert_eq!(info.user_agent, "Mozilla/5.0");
        assert_eq!(info.expires, Some(99));
        assert_eq!(info.kbps, Some(130));
        assert!(!info.is_fresh());
        assert_eq!(info.urls.len(), 1);
        assert!(parse("NA\tMozilla/5.0").is_none());
        assert!(parse("").is_none());
    }

    #[test]
    fn percent_encoding_round_trip() {
        assert_eq!(percent_decode("a%3Db%26c"), "a=b&c");
        assert_eq!(percent_decode("%zz%4"), "%zz%4");
        assert_eq!(percent_encode("AJfQ=_-"), "AJfQ%3D_-");
    }

    #[test]
    fn prefers_the_premium_format() {
        let page = serde_json::json!({ "streamingData": { "adaptiveFormats": [
            { "itag": 251 }, { "itag": 140 }, { "itag": 141 }] }});
        assert_eq!(best_format(&page, &FORMATS).unwrap()["itag"], 141);
        assert_eq!(best_format(&page, &FORMATS[1..]).unwrap()["itag"], 140);
        assert!(best_format(&Value::Null, &FORMATS).is_none());
    }

    /// Her resmi şarkı doğrudan yoldan, tam olarak ve bir saniyeden kısa sürede gelmeli.
    #[test]
    #[ignore = "Premium girişi ister"]
    fn direct_route_is_fast_and_complete() {
        let agent = crate::http_agent();
        let session = Session::load().expect("önce uygulamadan giriş yap");
        let login = std::sync::Arc::new(crate::login::Keeper::new(Some(session)));
        let client = Client::new(agent.clone(), login, true);
        solver::prepare(&agent);
        for id in ["qe8Q7mjxjig", "4D7u5KF7SP8", "a5uQMwRMHcs"] {
            let started = std::time::Instant::now();
            let info = ask_directly(id, &client).unwrap();
            let address = started.elapsed();
            let (kbps, loudness) = (info.kbps, info.loudness);
            let download = crate::stream::Download::start(agent.clone(), info).unwrap();
            while download.progress() == 0.0 && download.error().is_none() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let first = started.elapsed();
            println!("{id}: adres {address:.2?}, ilk ses {first:.2?}, {kbps:?} kbps, {loudness:?} dB");
            assert!(loudness.is_some(), "{id}: ses yüksekliği yazmıyor");
            while download.progress() < 1.0 && started.elapsed().as_secs() < 25 {
                assert_eq!(download.error(), None, "{id}");
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            assert_eq!(download.progress(), 1.0, "{id}");
            assert!(kbps > Some(200), "{id}: {kbps:?}");
        }
    }

    #[test]
    fn a_guest_gets_the_right_song_or_a_reason() {
        let page = |status: &str, video: &str| serde_json::json!({
            "playabilityStatus": { "status": status, "reason": "Sign in to confirm you’re not a bot" },
            "videoDetails": { "videoId": video },
            "streamingData": { "adaptiveFormats": [{ "itag": 251 }, { "itag": 140 }] } });
        assert_eq!(guest_format(&page("OK", "a"), "a").unwrap()["itag"], 140);
        assert!(guest_format(&page("OK", "b"), "a").is_err());
        assert!(is_robot_check(&guest_format(&page("LOGIN_REQUIRED", "a"), "a").unwrap_err()));
        assert!(guest_format(&Value::Null, "a").is_err());
    }

    /// Uygulamadaki gibi önce başı iner, sonra devamı istenir; aradaki bekleme sorun olmamalı.
    #[test]
    #[ignore = "internet ister"]
    fn guest_song_continues_after_its_head() {
        let agent = crate::http_agent();
        let login = std::sync::Arc::new(crate::login::Keeper::new(None));
        let client = Client::new(agent.clone(), login, true);
        std::thread::scope(|scope| {
            for (id, pause) in [("khnokW3Mw24", 0), ("khnokW3Mw24", 1), ("4D7u5KF7SP8", 4)] {
                let (client, agent) = (&client, agent.clone());
                scope.spawn(move || {
                    let info = resolve(id, client, Source::Guest).unwrap();
                    let download = crate::stream::Download::start_head(agent, info).unwrap();
                    while !download.has_head() && download.error().is_none() {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    std::thread::sleep(std::time::Duration::from_secs(pause));
                    let head = download.progress();
                    assert_eq!(download.error(), None, "{id}");
                    download.resume();
                    let started = std::time::Instant::now();
                    while download.progress() < 1.0 && download.error().is_none() && started.elapsed().as_secs() < 25 {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                    println!(
                        "{id} {pause} sn: başı %{:.0}, sonra {:.2?} içinde %{:.0}, {:?}",
                        head * 100.0, started.elapsed(), download.progress() * 100.0, download.error()
                    );
                    assert_eq!(download.progress(), 1.0, "{id}");
                });
            }
        });
    }

    /// Yarıda reddedilirse yt-dlp'nin adresinden sürüyoruz; ikisi baytı baytına aynı olmalı.
    #[test]
    #[ignore = "internet ve yt-dlp ister"]
    fn the_spare_is_the_same_file() {
        let login = std::sync::Arc::new(crate::login::Keeper::new(None));
        let client = Client::new(crate::http_agent(), login, true);
        std::thread::scope(|scope| {
            for id in ["khnokW3Mw24", "4D7u5KF7SP8", "hQfhk3VH8tE"] {
                let client = &client;
                scope.spawn(move || {
                    let info = resolve(id, client, Source::Guest).unwrap();
                    let started = std::time::Instant::now();
                    let spare = info.spare().expect("yedek adres yok");
                    println!("{id}: yedek {:.1?} sonra", started.elapsed());
                    assert_eq!((info.source, spare.source), (Source::Guest, Source::Anonymous));
                    for name in ["itag", "clen", "lmt"] {
                        let of = |info: &StreamInfo| parameter(&info.urls[0], name).map(str::to_owned);
                        assert!(of(&info).is_some() && of(&info) == of(&spare), "{id} {name}");
                    }
                });
            }
        });
    }

    /// Girişsiz şarkı da bir saniyeden kısa sürede ve tam olarak gelmeli; yt-dlp ve Node
    /// kullanılmadan.
    #[test]
    #[ignore = "internet ister"]
    fn guest_route_is_fast_and_complete() {
        let agent = crate::http_agent();
        let login = std::sync::Arc::new(crate::login::Keeper::new(None));
        let client = Client::new(agent.clone(), login, true);
        // Resmi şarkı, uzun şarkı ve kullanıcı yüklemesi.
        for id in ["qe8Q7mjxjig", "4D7u5KF7SP8", "hQfhk3VH8tE"] {
            let started = std::time::Instant::now();
            let info = resolve(id, &client, Source::Guest).unwrap();
            let address = started.elapsed();
            assert_eq!(info.source, Source::Guest, "{id}");
            let (kbps, loudness) = (info.kbps, info.loudness);
            let download = crate::stream::Download::start(agent.clone(), info).unwrap();
            while download.progress() == 0.0 && download.error().is_none() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let first = started.elapsed();
            println!("{id}: adres {address:.2?}, ilk ses {first:.2?}, {kbps:?} kbps, {loudness:?} LUFS");
            while download.progress() < 1.0 && started.elapsed().as_secs() < 25 {
                assert_eq!(download.error(), None, "{id}");
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            assert_eq!(download.progress(), 1.0, "{id}");
            assert!(first.as_secs() < 2, "{id}");
        }
    }

    #[test]
    fn builds_the_fallback_server_address() {
        let url = "https://rr1---sn-yakin.googlevideo.com/videoplayback?id=1&mn=sn-yakin%2Csn-uzak&fvip=3";
        assert_eq!(
            fallback_url(url).unwrap(),
            "https://rr3---sn-uzak.googlevideo.com/videoplayback?id=1&mn=sn-yakin%2Csn-uzak&fvip=3"
        );
        assert_eq!(fallback_url("https://x.googlevideo.com/v?mn=sn-tek&fvip=3"), None);
        let piece = "https://rr1---sn-yakin.googlevideo.com/videoplayback/id/1/mn/sn-yakin,sn-uzak/fvip/4/file/seg.ts";
        assert_eq!(
            fallback_url(piece).unwrap(),
            "https://rr4---sn-uzak.googlevideo.com/videoplayback/id/1/mn/sn-yakin,sn-uzak/fvip/4/file/seg.ts"
        );
    }

    /// Verilen şarkılarda YouTube hangi kaliteleri sunuyor? `TINI_SARKILAR=kimlik,kimlik`
    #[test]
    #[ignore = "Premium girişi ister"]
    fn which_formats_exist() {
        let login = std::sync::Arc::new(crate::login::Keeper::new(Session::load()));
        let client = Client::new(crate::http_agent(), login, true);
        solver::prepare(&client.agent);
        let timestamp = solver::ready().unwrap().timestamp;
        println!("Premium: {:?}", has_premium(&client));
        for id in std::env::var("TINI_SARKILAR").unwrap().split(',') {
            let page = client.player(id, timestamp).unwrap();
            let formats = page.pointer("/streamingData/adaptiveFormats").and_then(Value::as_array);
            let sounds = formats.into_iter().flatten().filter(|f| f["audioQuality"].is_string());
            let sounds = sounds.map(|f| format!("{}:{}", f["itag"], f["averageBitrate"].as_u64().unwrap_or(0) / 1000));
            println!("{id} {} {:?}", page["videoDetails"]["musicVideoType"], sounds.collect::<Vec<_>>());
        }
    }

    /// Uygulamadan Premium hesapla giriş yapılmış olmalı.
    #[test]
    #[ignore = "Premium girişi ister"]
    fn premium_songs_download_completely() {
        let session = Session::load().expect("önce uygulamadan giriş yap");
        // İlki resmi şarkı; ikincisi kullanıcı yüklemesi, onların 256'lık hâli olmaz.
        for (id, at_least) in [("4D7u5KF7SP8", 200), ("hQfhk3VH8tE", 100)] {
            let started = std::time::Instant::now();
            let info = run_yt_dlp(&yt_dlp_copies()[0], id, Some(&session), &FORMATS).unwrap();
            println!("{id}: adres {:.1} sn", started.elapsed().as_secs_f32());
            assert!(info.kbps > Some(at_least), "{id} kalitesi: {:?}", info.kbps);
            let download = crate::stream::Download::start(crate::http_agent(), info).unwrap();
            let start = std::time::Instant::now();
            while download.progress() < 1.0 && start.elapsed().as_secs() < 30 {
                assert_eq!(download.error(), None, "{id}");
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            assert_eq!(download.progress(), 1.0, "{id}");
        }
    }
}
