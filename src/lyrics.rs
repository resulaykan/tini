//! Şarkı sözleri: varsa her satırın söylendiği anla birlikte.

use serde_json::Value;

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
}
