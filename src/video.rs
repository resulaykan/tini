//! macOS donanım hızlandırmalı şarkı videosu (klip) çözücü ve AVFoundation köprüsü.
//!
//! Ses her zamanki gibi Tını'nın kendi ses motorundan (EQ, hız, ses eşitleme, spektrum)
//! çalar; video ise sessiz `AVPlayerLayer` olarak kapak alanına sıfır kopya ile yerleşip
//! ses saatine kilitlenir.

use std::ffi::CString;
use std::process::Command;

use serde_json::Value;

use crate::api::{Client, Kind, Track};
use crate::feed::{Feed, Items, Target};
use crate::repair::{self, Tool};
use crate::resolver;
use crate::session;

const USER_AGENT: &str = "Mozilla/5.0";

/// Çözülen bir video akışı.
#[derive(Clone, Debug)]
pub struct ResolvedVideo {
    /// Video akışının ait olduğu YouTube video kimliği.
    pub video_id: String,
    /// `AVPlayer`'a verilecek HLS (`.m3u8`) ya da doğrudan MP4 adresi.
    pub url: String,
    pub user_agent: String,
    /// Asıl şarkının `id`sinden farklı bir klibe geçildi mi?
    /// Geçildiyse dudak senkronu için ses de bu `video_id`'den çalınır.
    pub switched: bool,
    /// Videonun süresi (saniye), biliniyorsa.
    pub seconds: Option<u32>,
}

/// Video oynatıcının anlık durumu (`macos/bridge.m` ile uyumlu).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Empty,
    Loading,
    Ready,
    Failed,
}

/// Klip gerçekten yok. İnternet kesintisi gibi sorunlar kendi mesajıyla dönüyor ki yeniden denenebilsin.
pub const NO_VIDEO: &str = "Bu şarkının videosu yok";

unsafe extern "C" {
    fn tini_macos_video_load(url: *const std::ffi::c_char, user_agent: *const std::ffi::c_char, start_secs: f64);
    fn tini_macos_video_sync(
        visible: i32,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        cx: f64,
        cy: f64,
        cw: f64,
        ch: f64,
        playing: i32,
        audio_secs: f64,
        speed: f64,
    );
    fn tini_macos_video_seek(secs: f64);
    fn tini_macos_video_status() -> i32;
    fn tini_macos_video_stop();
}

/// `AVPlayer` sarmalayıcısı. Yalnızca arayüz thread'inden çağrılır.
pub struct VideoPlayer {
    loaded_url: Option<String>,
}

impl Default for VideoPlayer {
    fn default() -> Self {
        Self { loaded_url: None }
    }
}

impl VideoPlayer {
    pub fn load(&mut self, url: &str, user_agent: &str, start_secs: f64) {
        if self.loaded_url.as_deref() == Some(url) {
            return;
        }
        let Ok(c_url) = CString::new(url) else { return };
        let Ok(c_ua) = CString::new(user_agent) else { return };
        self.loaded_url = Some(url.to_owned());
        unsafe { tini_macos_video_load(c_url.as_ptr(), c_ua.as_ptr(), start_secs.max(0.0)) };
    }

    pub fn sync(
        &self,
        visible: bool,
        rect: Option<egui::Rect>,
        cutout: Option<egui::Rect>,
        playing: bool,
        audio_secs: f64,
        speed: f32,
    ) {
        let (x, y, w, h) = match rect {
            Some(r) if visible && r.width() > 2.0 && r.height() > 2.0 => {
                (f64::from(r.left()), f64::from(r.top()), f64::from(r.width()), f64::from(r.height()))
            }
            _ => (0.0, 0.0, 0.0, 0.0),
        };
        let (cx, cy, cw, ch) = match (rect, cutout) {
            (Some(r), Some(c)) if visible && r.intersects(c) => {
                (f64::from(c.left()), f64::from(c.top()), f64::from(c.width()), f64::from(c.height()))
            }
            _ => (0.0, 0.0, 0.0, 0.0),
        };
        let show = i32::from(visible && w > 2.0 && h > 2.0);
        unsafe {
            tini_macos_video_sync(
                show,
                x,
                y,
                w,
                h,
                cx,
                cy,
                cw,
                ch,
                i32::from(playing),
                audio_secs.max(0.0),
                f64::from(speed).clamp(0.25, 3.0),
            );
        }
    }

    pub fn seek(&self, secs: f64) {
        if self.loaded_url.is_some() {
            unsafe { tini_macos_video_seek(secs.max(0.0)) };
        }
    }

    pub fn status(&self) -> Status {
        if self.loaded_url.is_none() {
            return Status::Empty;
        }
        match unsafe { tini_macos_video_status() } {
            1 => Status::Loading,
            2 => Status::Ready,
            3 => Status::Failed,
            _ => Status::Empty,
        }
    }

    pub fn stop(&mut self) {
        if self.loaded_url.take().is_some() {
            unsafe { tini_macos_video_stop() };
        }
    }
}

/// Pencere simge durumuna alındığında ya da saklandığında video katmanını gizleyip duraklatır.
pub fn hide_overlay() {
    unsafe { tini_macos_video_sync(0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0, 0.0, 1.0) };
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Bir şarkı için en iyi müzik videosu akışını bulur (arka plan thread'inde çağır).
///
/// Sırayla:
/// 1. YouTube Music `counterpart` (resmi klip karşılığı) varsa doğrudan onu çözer.
/// 2. Şarkının kendi akışı zaten geniş ekran video (klip/canlı/UGC) ise sesi hiç bölmeden
///    doğrudan onu kullanır.
/// 3. Şarkı yalnızca kare kapaklı ses (ATV) ise YouTube Music Videolar'da resmi klibini arar.
///
/// Hiçbiri yoksa `NO_VIDEO`; arada bakılamayan olduysa onun hatası döner.
pub fn resolve(client: &Client, track: &Track) -> Result<ResolvedVideo, String> {
    let mut trouble = None;
    let mut look = |id: &str| match resolve_id(client, id) {
        Ok(stream) => Some(stream).filter(StreamCandidate::is_widescreen),
        Err(e) => {
            if e != NO_VIDEO {
                trouble.get_or_insert(e);
            }
            None
        }
    };
    let resolved = |id: &str, stream: StreamCandidate, seconds: Option<u32>| ResolvedVideo {
        video_id: id.to_owned(),
        url: stream.url,
        user_agent: USER_AGENT.into(),
        switched: id != track.id,
        seconds: stream.seconds.or(seconds),
    };

    // Kendisi klip olan parçanın karşılığı kare kapaklı sesi oluyor; ona bakmaya gerek yok.
    if let Some(counterpart) = track.video_id.as_deref().filter(|id| *id != track.id && !track.is_video)
        && let Some(stream) = look(counterpart)
    {
        return Ok(resolved(counterpart, stream, None));
    }
    if let Some(stream) = look(&track.id) {
        return Ok(resolved(&track.id, stream, None));
    }
    match search_clip(client, track) {
        Ok(Some(found)) if found.id != track.id => {
            if let Some(stream) = look(&found.id) {
                return Ok(resolved(&found.id, stream, found.seconds));
            }
        }
        Ok(_) => {}
        Err(e) => trouble = trouble.or(Some(e)),
    }
    Err(trouble.unwrap_or_else(|| NO_VIDEO.into()))
}

struct StreamCandidate {
    url: String,
    width: u32,
    height: u32,
    seconds: Option<u32>,
}

impl StreamCandidate {
    fn is_widescreen(&self) -> bool {
        self.width > self.height + 16
    }
}

fn resolve_id(client: &Client, video_id: &str) -> Result<StreamCandidate, String> {
    match resolve_guest_hls(client, video_id) {
        Ok(stream) => Ok(stream),
        Err(guest_err) => resolve_yt_dlp_hls(client, video_id).map_err(|_| guest_err),
    }
}

fn resolve_guest_hls(client: &Client, video_id: &str) -> Result<StreamCandidate, String> {
    let page = client.guest_player(video_id).map_err(|e| e.to_string())?;
    if page.pointer("/playabilityStatus/status").and_then(Value::as_str) != Some("OK") {
        let reason = page
            .pointer("/playabilityStatus/reason")
            .and_then(Value::as_str)
            .unwrap_or("Video açılamadı");
        return Err(reason.to_owned());
    }
    if page.pointer("/videoDetails/videoId").and_then(Value::as_str) != Some(video_id) {
        return Err("YouTube başka bir video gönderdi".into());
    }
    let seconds = page
        .pointer("/videoDetails/lengthSeconds")
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<u32>().ok());
    let hls = page
        .pointer("/streamingData/hlsManifestUrl")
        .and_then(Value::as_str)
        .ok_or(NO_VIDEO)?;

    // Master HLS manifestini indirip 1080p'ye kadar en net H.264 (avc1) çeşidini seç.
    let best = fetch_m3u8(&client.agent, hls)
        .ok()
        .and_then(|body| pick_best_hls_variant(&body));

    match best {
        Some(v) => Ok(StreamCandidate { url: v.url, width: v.width, height: v.height, seconds }),
        None => {
            // Manifest çözülemezse doğrudan master HLS adresini AVPlayer'a ver.
            let (width, height) = best_adaptive_size(&page).unwrap_or((1280, 720));
            Ok(StreamCandidate { url: hls.to_owned(), width, height, seconds })
        }
    }
}

/// Girişsiz VISIONOS yolu engellenirse kurulu yt-dlp (varsa çerezlerle) ile H.264 HLS akışı ister.
fn resolve_yt_dlp_hls(client: &Client, video_id: &str) -> Result<StreamCandidate, String> {
    let exe = resolver::yt_dlp_copies().into_iter().next().ok_or("yt-dlp yok")?;
    let cookies = client
        .login
        .current()
        .as_deref()
        .map(session::Session::cookie_file)
        .transpose()
        .map_err(|e| e.to_string())?;
    let node = Tool::Node
        .own(&session::data_dir())
        .or_else(|| Tool::Node.on_path())
        .map_or_else(|| "node".into(), |p| format!("node:{}", p.display()));

    let mut cmd = Command::new(exe);
    cmd.args(["--ignore-config", "--no-playlist", "--no-warnings"])
        .args(["--socket-timeout", "15"])
        .args(["--js-runtimes", &node])
        .args(["-f", "270/232/231/230/229/269"])
        .args(["--print", "%(url)s\t%(width)s\t%(height)s\t%(duration)s"])
        .arg(format!("https://music.youtube.com/watch?v={video_id}"));
    if let Some(file) = &cookies {
        cmd.arg("--cookies").arg(file.path());
    }
    let output = {
        let _reading = repair::IN_USE.read().unwrap_or_else(|e| e.into_inner());
        cmd.output().map_err(|e| e.to_string())?
    };
    if !output.status.success() {
        return Err("yt-dlp video bulamadı".into());
    }
    let line = String::from_utf8_lossy(&output.stdout);
    let mut fields = line.lines().next().ok_or("boş çıktı")?.split('\t');
    let url = fields.next().filter(|u| u.starts_with("https://")).ok_or("adres yok")?;
    let width = fields.next().and_then(|s| s.trim().parse().ok()).unwrap_or(1280);
    let height = fields.next().and_then(|s| s.trim().parse().ok()).unwrap_or(720);
    let seconds = fields.next().and_then(|s| s.trim().parse::<f64>().ok()).map(|s| s.round() as u32);
    Ok(StreamCandidate { url: url.to_owned(), width, height, seconds })
}

fn fetch_m3u8(agent: &ureq::Agent, url: &str) -> Result<String, String> {
    let mut response = agent
        .get(url)
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|e| e.to_string())?;
    response.body_mut().read_to_string().map_err(|e| e.to_string())
}

fn best_adaptive_size(page: &Value) -> Option<(u32, u32)> {
    page.pointer("/streamingData/adaptiveFormats")?
        .as_array()?
        .iter()
        .filter_map(|f| Some((f["width"].as_u64()? as u32, f["height"].as_u64()? as u32)))
        .max_by_key(|(w, h)| (*h).min(1080) * 10_000 + *w)
}

#[derive(Debug, PartialEq, Eq)]
struct HlsVariant {
    url: String,
    width: u32,
    height: u32,
    bandwidth: u64,
}

/// Master `.m3u8` içinden 1080p'ye kadar en iyi H.264 (`avc1`) video çeşidini seçer.
fn pick_best_hls_variant(manifest: &str) -> Option<HlsVariant> {
    let mut best: Option<HlsVariant> = None;
    let mut lines = manifest.lines().peekable();
    while let Some(line) = lines.next() {
        let Some(attrs) = line.strip_prefix("#EXT-X-STREAM-INF:") else { continue };
        let Some(url) = lines.find(|l| !l.trim().is_empty() && !l.starts_with('#')) else { break };
        if !url.starts_with("https://") {
            continue;
        }
        // Apple VideoToolbox donanım çözücüsü için H.264 (avc1) tercih edilir.
        let is_h264 = attrs.contains("avc1");
        if !is_h264 {
            continue;
        }
        let Some((width, height)) = parse_resolution(attrs) else { continue };
        if height > 1080 {
            continue;
        }
        let bandwidth = parse_u64_attr(attrs, "BANDWIDTH=").unwrap_or(0);
        let candidate = HlsVariant { url: url.trim().to_owned(), width, height, bandwidth };
        let better = match &best {
            None => true,
            Some(old) => (candidate.height, candidate.width, candidate.bandwidth)
                > (old.height, old.width, old.bandwidth),
        };
        if better {
            best = Some(candidate);
        }
    }
    best
}

fn parse_resolution(attrs: &str) -> Option<(u32, u32)> {
    let rest = attrs.split("RESOLUTION=").nth(1)?;
    let pair = rest.split(',').next()?;
    let (w, h) = pair.split_once('x')?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}

fn parse_u64_attr(attrs: &str, key: &str) -> Option<u64> {
    let rest = attrs.split(key).nth(1)?;
    rest.split(',').next()?.trim().parse().ok()
}

/// Şarkı adı + sanatçıyla YouTube Music Videolar sekmesinde resmi klibi arar.
fn search_clip(client: &Client, track: &Track) -> Result<Option<Track>, String> {
    let query = format!("{} {}", track.artist, track.title);
    let query = query.trim();
    if query.is_empty() {
        return Ok(None);
    }
    let feed = client.search(query, Kind::Videos).map_err(|e| e.to_string())?;
    let candidates = video_candidates(&feed);
    let title_words = significant_words(&track.title);
    let artist_words = significant_words(&track.artist);
    let found = candidates.into_iter().find(|cand| {
        let cand_title = cand.title.to_lowercase();
        let cand_artist = cand.artist.to_lowercase();
        if cand_artist.contains(" - topic") || cand_title.contains("official audio") {
            return false;
        }
        let title_ok = title_words.is_empty()
            || title_words.iter().any(|w| cand_title.contains(w));
        let artist_ok = artist_words.is_empty()
            || artist_words.iter().any(|w| cand_artist.contains(w) || cand_title.contains(w));
        title_ok && artist_ok
    });
    Ok(found)
}

fn video_candidates(feed: &Feed) -> Vec<Track> {
    let mut out = Vec::new();
    if let Some(top) = &feed.top {
        if let Target::Song(t) = &top.card.target {
            out.push(t.clone());
        }
        out.extend(top.tracks.iter().cloned());
    }
    for shelf in &feed.shelves {
        match &shelf.items {
            Items::Tracks(tracks) => out.extend(tracks.iter().cloned()),
            Items::Cards(cards) => {
                for card in cards {
                    if let Target::Song(t) = &card.target {
                        out.push(t.clone());
                    }
                }
            }
            Items::Tags(_) => {}
        }
    }
    out
}

fn significant_words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| w.chars().count() >= 3)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_highest_h264_up_to_1080p() {
        let m3u8 = "\
#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=689468,CODECS=\"avc1.4D401E,mp4a.40.2\",RESOLUTION=854x480
https://example.com/480.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=2733651,CODECS=\"avc1.640028,mp4a.40.2\",RESOLUTION=1920x1080
https://example.com/1080.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=2879499,CODECS=\"vp09.00.40.08,mp4a.40.2\",RESOLUTION=1920x1080
https://example.com/1080-vp9.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=1244101,CODECS=\"avc1.4D401F,mp4a.40.2\",RESOLUTION=1280x720
https://example.com/720.m3u8
";
        let picked = pick_best_hls_variant(m3u8).unwrap();
        assert_eq!(picked.url, "https://example.com/1080.m3u8");
        assert_eq!((picked.width, picked.height), (1920, 1080));
    }

    #[test]
    fn skips_4k_and_prefers_1080p() {
        let m3u8 = "\
#EXT-X-STREAM-INF:BANDWIDTH=8000000,CODECS=\"avc1.640033\",RESOLUTION=3840x2160
https://example.com/4k.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=1200000,CODECS=\"avc1.4D401F\",RESOLUTION=1280x720
https://example.com/720.m3u8
";
        let picked = pick_best_hls_variant(m3u8).unwrap();
        assert_eq!(picked.url, "https://example.com/720.m3u8");
    }

    /// Klibi olan bulunmalı, olmayan "yok" demeli; ikisi de bağlantı hatasıyla karışmamalı.
    #[test]
    #[ignore = "internet ister"]
    fn clips_are_told_apart() {
        let login = std::sync::Arc::new(crate::login::Keeper::new(None));
        let client = Client::new(crate::http_agent(), login.clone(), true);
        let feed = client.search("Kenan Doğulu Ara Beni Lütfen", Kind::Songs).unwrap();
        let song = video_candidates(&feed).into_iter().next().unwrap();
        let clip = resolve(&client, &song).unwrap();
        println!("{} - {}: {} ({:?} sn)", song.artist, song.title, clip.video_id, clip.seconds);
        // Aynı ses, ama adı hiçbir klibe uymuyor.
        let unknown = Track { title: "qzxjwv".into(), artist: "wvqkzj".into(), video_id: None, is_video: false, ..song };
        assert_eq!(resolve(&client, &unknown).err().as_deref(), Some(NO_VIDEO));

        let nowhere = ureq::Proxy::new("http://127.0.0.1:9").unwrap();
        let offline: ureq::Agent = ureq::Agent::config_builder().proxy(Some(nowhere)).build().into();
        let error = resolve(&Client::new(offline, login, true), &unknown).err().unwrap();
        println!("internet yokken: {error}");
        assert_ne!(error, NO_VIDEO);
    }
}
