//! Şarkı sözleri: varsa her satırın söylendiği anla birlikte.

use std::time::Duration;

use serde_json::Value;

use crate::api::Track;
use crate::parse::{first, joined};
use crate::translate;

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// Satırın başladığı saniye; zamansız sözlerde hep 0.
    pub start: f64,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lyrics {
    pub lines: Vec<Line>,
    /// Satırların zamanı belli mi? Belliyse şarkıyla birlikte akar.
    pub timed: bool,
    /// "Kaynak: Musixmatch"
    pub source: String,
}

impl Lyrics {
    pub fn timed(page: &Value) -> Option<Self> {
        let data = first(page, "timedLyricsModel")?.get("lyricsData")?;
        let lines = data["timedLyricsData"].as_array()?.iter().filter_map(|line| {
            let start = line.pointer("/cueRange/startTimeMilliseconds")?;
            // Sayı bazen yazı olarak geliyor.
            let start = start.as_f64().or_else(|| start.as_str()?.parse().ok())?;
            let text = line["lyricLine"].as_str()?.trim();
            // Sözsüz bölümler boş ya da nota işaretiyle geliyor; hepsi aynı görünsün.
            let text = if text.is_empty() { "♪" } else { text };
            Some(Line { start: start / 1000.0, text: text.to_owned() })
        });
        let mut lines = lines.collect::<Vec<_>>();
        lines.sort_by(|a, b| a.start.total_cmp(&b.start));
        let source = data["sourceMessage"].as_str().unwrap_or_default().to_owned();
        (!lines.is_empty()).then_some(Self { lines, timed: true, source })
    }

    pub fn plain(page: &Value) -> Option<Self> {
        let shelf = first(page, "musicDescriptionShelfRenderer")?;
        let text = joined(shelf.pointer("/description/runs"));
        if text.trim().is_empty() {
            return None;
        }
        let lines = text.trim().lines().map(|line| Line { start: 0.0, text: line.trim().to_owned() });
        let source = joined(shelf.pointer("/footer/runs"));
        Some(Self { lines: lines.collect(), timed: false, source })
    }

    pub fn from_lrc(lrc: &str, source: &str) -> Option<Self> {
        let mut lines = Vec::new();
        for raw in lrc.lines() {
            let mut rest = raw.trim();
            let mut stamps = Vec::new();
            while let Some(after) = rest.strip_prefix('[') {
                let Some((tag, tail)) = after.split_once(']') else { break };
                let Some(secs) = parse_lrc_time(tag) else { break };
                stamps.push(secs);
                rest = tail;
            }
            if stamps.is_empty() {
                continue;
            }
            let text = rest.trim();
            let text = if text.is_empty() { "♪" } else { text };
            for start in stamps {
                lines.push(Line { start, text: text.to_owned() });
            }
        }
        lines.sort_by(|a, b| a.start.total_cmp(&b.start));
        (!lines.is_empty()).then_some(Self { lines, timed: true, source: source.to_owned() })
    }

    pub fn is_turkish(&self) -> bool {
        translate::is_turkish(self.lines.iter().map(|line| line.text.as_str()))
    }

    /// Şarkının bu saniyesinde söylenen satır.
    pub fn line_at(&self, seconds: f64) -> Option<usize> {
        if !self.timed {
            return None;
        }
        self.lines.partition_point(|line| line.start <= seconds).checked_sub(1)
    }
}

/// `[mm:ss.xx]` veya `[mm:ss.xxx]` → saniye.
fn parse_lrc_time(tag: &str) -> Option<f64> {
    let (min, sec) = tag.split_once(':')?;
    let min: f64 = min.trim().parse().ok()?;
    let sec: f64 = sec.trim().parse().ok()?;
    (min >= 0.0 && (0.0..60.0).contains(&sec)).then_some(min * 60.0 + sec)
}

/// YouTube Music zamanlı söz vermediyse LRCLIB'den gerçek zamanlı `[dk:sn]` söz arar.
pub fn from_lrclib(agent: &ureq::Agent, track: &Track) -> Option<Lyrics> {
    let title = track.title.trim();
    let artist = track.artist.trim();
    if title.is_empty() {
        return None;
    }

    let get_json = |url: &str, params: &[(&str, String)]| -> Option<Value> {
        let mut req = agent
            .get(url)
            .config()
            .timeout_global(Some(Duration::from_secs(4)))
            .build()
            .header("User-Agent", "Tini/0.3.0 (macOS)");
        for (k, v) in params {
            req = req.query(*k, v);
        }
        req.call().ok()?.body_mut().read_json().ok()
    };

    // 1) Önce tam eşleşme: /api/get
    if !artist.is_empty() {
        let mut params = vec![("track_name", title.to_owned()), ("artist_name", artist.to_owned())];
        if let Some(album) = track.album.as_deref().filter(|a| !a.trim().is_empty()) {
            params.push(("album_name", album.trim().to_owned()));
        }
        if let Some(secs) = track.seconds {
            params.push(("duration", secs.to_string()));
        }
        if let Some(value) = get_json("https://lrclib.net/api/get", &params)
            && let Some(synced) = value["syncedLyrics"].as_str()
            && let Some(lyrics) = Lyrics::from_lrc(synced, "Kaynak: LRCLIB")
        {
            return Some(lyrics);
        }
    }

    // 2) Olmazsa /api/search ile süreye en yakın zamanlı sonucu seç.
    let q = if artist.is_empty() { title.to_owned() } else { format!("{artist} {title}") };
    let list = get_json("https://lrclib.net/api/search", &[("q", q)])?;
    let items = list.as_array()?;
    let mut best: Option<(f64, Lyrics)> = None;
    for item in items {
        let Some(synced) = item["syncedLyrics"].as_str() else { continue };
        let diff = match (track.seconds, item["duration"].as_f64()) {
            (Some(want), Some(got)) => {
                let d = (f64::from(want) - got).abs();
                if d > 8.0 {
                    continue;
                }
                d
            }
            _ => 4.0,
        };
        if let Some(lyrics) = Lyrics::from_lrc(synced, "Kaynak: LRCLIB")
            && best.as_ref().is_none_or(|(best_d, _)| diff < *best_d)
        {
            best = Some((diff, lyrics));
        }
    }
    best.map(|(_, lyrics)| lyrics)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn follows_the_song() {
        let line = |start: &str, text: &str| {
            json!({ "lyricLine": text, "cueRange": { "startTimeMilliseconds": start } })
        };
        let page = json!({ "x": { "timedLyricsModel": { "lyricsData": {
            "sourceMessage": "Kaynak: Deneme",
            "timedLyricsData": [line("1500", ""), line("4000", "bir"), line("6500", "iki")] }}}});
        let lyrics = Lyrics::timed(&page).unwrap();
        assert_eq!(lyrics.source, "Kaynak: Deneme");
        assert_eq!(lyrics.lines[0].text, "♪");
        let at = [0.0, 1.5, 3.9, 4.0, 100.0].map(|seconds| lyrics.line_at(seconds));
        assert_eq!(at, [None, Some(0), Some(0), Some(1), Some(2)]);
    }

    #[test]
    fn untimed_lyrics_do_not_move() {
        let runs = |text: &str| json!({ "runs": [{ "text": text }] });
        let page = json!({ "musicDescriptionShelfRenderer": {
            "description": runs("bir\r\n\r\niki\n"), "footer": runs("Kaynak: Deneme") }});
        let lyrics = Lyrics::plain(&page).unwrap();
        let lines = lyrics.lines.iter().map(|line| line.text.as_str()).collect::<Vec<_>>();
        assert_eq!(lines, ["bir", "", "iki"]);
        assert_eq!(lyrics.line_at(10.0), None);
        assert_eq!(Lyrics::plain(&json!({})), None);
    }

    #[test]
    fn parses_synced_lrc() {
        let lrc = "[ar:Test]\n[00:01.50] \n[00:04.25][00:10.00]Nakarat\n[00:06.500]Satır";
        let lyrics = Lyrics::from_lrc(lrc, "Kaynak: LRCLIB").unwrap();
        assert!(lyrics.timed);
        assert_eq!(lyrics.source, "Kaynak: LRCLIB");
        assert_eq!(lyrics.lines.len(), 4);
        assert_eq!((lyrics.lines[0].start, lyrics.lines[0].text.as_str()), (1.5, "♪"));
        assert_eq!((lyrics.lines[1].start, lyrics.lines[1].text.as_str()), (4.25, "Nakarat"));
        assert_eq!((lyrics.lines[2].start, lyrics.lines[2].text.as_str()), (6.5, "Satır"));
        assert_eq!((lyrics.lines[3].start, lyrics.lines[3].text.as_str()), (10.0, "Nakarat"));
    }
}
