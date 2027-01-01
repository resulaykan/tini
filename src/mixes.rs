//! Sana özel karışıklar: dinleme istatistiklerinden bu bilgisayarda hazırlanan listeler.
//!
//! Uygulamanın gerisi için sıradan birer oynatma listesi; tek farkları, kimlikleri
//! `tini:` ile başladığı için şarkılarının YouTube'dan değil buradan istenmesi.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use crate::api::{Playlist, Track};
use crate::feed::{Card, Items, Shelf, Target};
use crate::stats::{DAY, Play};

const PREFIX: &str = "tini:";
/// Bir karışıkta en az ve en çok bu kadar şarkı olur; daha azı liste gibi durmuyor.
const LEAST: usize = 5;
const MOST: usize = 50;

/// Kimliği, adı ve açıklaması.
const MIXES: [(&str, &str, &str); 5] = [
    ("tini:ay", "Bu ay en çok dinlediklerin", "Son 30 günde en çok açtıkların"),
    ("tini:ozlenen", "Çoktandır açmadıkların", "Eskiden çok dinleyip bir aydır açmadıkların"),
    ("tini:yeni", "Yeni keşiflerin", "Son iki haftada tanışıp yeniden açtıkların"),
    ("tini:gece", "Gece dinlediklerin", "Saat 22 ile 5 arasında en çok açtıkların"),
    ("tini:bikilmayan", "Bıkmadıkların", "Haftalardır dönüp dolaşıp açtıkların"),
];

/// Bir şarkının bütün dinlenmelerinin özeti.
struct Song<'a> {
    track: &'a Track,
    first: i64,
    last: i64,
    plays: usize,
    /// Son 30 gündeki, geceki dinlenmeler ve dinlendiği farklı haftalar.
    recent: usize,
    night: usize,
    weeks: HashSet<i64>,
}

pub fn is_mix(id: &str) -> bool {
    id.starts_with(PREFIX)
}

/// Yeterince şarkısı olan karışıklar tek rafta; hiçbiri yoksa `None`.
pub fn shelf(plays: &[Play], now: i64) -> Option<Shelf> {
    let card = |(id, title, about): (&str, &str, &str)| {
        let tracks = tracks(plays, id, now);
        let thumb = tracks.first()?.thumb.clone();
        let subtitle = format!("{} şarkı • {}", tracks.len(), artists(&tracks));
        let (title, about) = (title.to_owned(), about.to_owned());
        let (id, names) = (id.into(), Vec::new());
        let list = Playlist { id, title: title.clone(), subtitle: about, names, thumb: thumb.clone() };
        Some(Card { title, subtitle, names: Vec::new(), thumb, target: Target::List(list) })
    };
    let cards = MIXES.into_iter().filter_map(card).collect::<Vec<_>>();
    (!cards.is_empty()).then(|| Shelf {
        title: "Sana özel karışıklar".into(),
        link: None,
        strapline: String::new(),
        items: Items::Cards(cards),
        sideways: true,
        more: None,
    })
}

/// Karışığın şarkıları, en öndekinden başlayarak. Yeterli şarkı yoksa boş.
pub fn tracks(plays: &[Play], id: &str, now: i64) -> Vec<Track> {
    let songs = songs(plays, now);
    let began = plays.iter().map(|play| play.at).min().unwrap_or(now);
    let mut chosen = match id {
        "tini:ay" => pick(songs, |s| (s.recent > 0).then_some(s.recent)),
        "tini:ozlenen" => pick(songs, |s| (s.plays >= 3 && s.last < now - 30 * DAY).then_some(s.plays)),
        // Sayım yeni başladıysa her şey yeni görünür; üç hafta geçsin.
        "tini:yeni" if began > now - 21 * DAY => Vec::new(),
        "tini:yeni" => pick(songs, |s| (s.plays >= 2 && s.first > now - 14 * DAY).then_some(s.plays)),
        "tini:gece" => pick(songs, |s| (s.night > 0).then_some(s.night)),
        "tini:bikilmayan" => pick(songs, |s| (s.weeks.len() >= 4).then_some(s.weeks.len())),
        _ => Vec::new(),
    };
    if chosen.len() < LEAST {
        chosen.clear();
    }
    chosen
}

/// `score` verilen şarkılar, puanı yüksek olan önde; eşitlikte son dinlenen önde.
fn pick(songs: Vec<Song<'_>>, score: impl Fn(&Song<'_>) -> Option<usize>) -> Vec<Track> {
    let mut scored = songs.iter().filter_map(|song| Some((score(song)?, song))).collect::<Vec<_>>();
    scored.sort_by_key(|(score, song)| (Reverse(*score), Reverse(song.last), song.track.id.as_str()));
    scored.into_iter().take(MOST).map(|(_, song)| song.track.clone()).collect()
}

fn songs(plays: &[Play], now: i64) -> Vec<Song<'_>> {
    let mut songs = HashMap::<&str, Song<'_>>::new();
    for play in plays {
        let new = || Song {
            track: &play.track,
            first: play.at,
            last: play.at,
            plays: 0,
            recent: 0,
            night: 0,
            weeks: HashSet::new(),
        };
        let song = songs.entry(&play.track.id).or_insert_with(new);
        let hour = play.at.rem_euclid(DAY) / 3600;
        song.track = &play.track; // en yeni kaydın kapağı ve adı geçerli
        song.first = song.first.min(play.at);
        song.last = song.last.max(play.at);
        song.plays += 1;
        song.recent += usize::from(play.at > now - 30 * DAY);
        song.night += usize::from(!(5..22).contains(&hour));
        song.weeks.insert(play.at.div_euclid(7 * DAY));
    }
    songs.into_values().collect()
}

/// "Tarkan, Sezen Aksu, Duman"
fn artists(tracks: &[Track]) -> String {
    let mut names = Vec::<&str>::new();
    for track in tracks {
        if !track.artist.is_empty() && !names.contains(&track.artist.as_str()) {
            names.push(&track.artist);
        }
    }
    names.truncate(3);
    names.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 20_000 * DAY + 15 * 3600;

    /// `days` gün önce, `hour` saatinde.
    fn play(id: &str, days: i64, hour: i64) -> Play {
        let track = Track { id: id.into(), artist: format!("Sanatçı {id}"), ..Track::default() };
        Play { at: (20_000 - days) * DAY + hour * 3600, seconds: 200, track }
    }

    fn ids(plays: &[Play], id: &str) -> String {
        tracks(plays, id, NOW).into_iter().map(|track| track.id).collect()
    }

    #[test]
    fn mixes_need_a_few_songs() {
        let four = ["a", "b", "c", "d"].map(|id| play(id, 1, 12));
        assert!(shelf(&four, NOW).is_none() && shelf(&[], NOW).is_none());
        let five = ["a", "b", "c", "d", "e"].map(|id| play(id, 1, 12));
        let Items::Cards(cards) = shelf(&five, NOW).unwrap().items else { panic!() };
        assert_eq!(cards.len(), 1);
        assert!(cards[0].subtitle.starts_with("5 şarkı • Sanatçı "), "{}", cards[0].subtitle);
    }

    #[test]
    fn songs_land_in_the_right_mix() {
        let mut plays = Vec::new();
        for (i, id) in ["a", "b", "c", "d", "e"].into_iter().enumerate() {
            // Küçük harfler eskiden çok dinlenmiş, sonra unutulmuş; "a" en çok.
            plays.extend((0..8 - i as i64).map(|n| play(id, 40 + n, 12)));
        }
        for (i, id) in ["V", "W", "X", "Y", "Z"].into_iter().enumerate() {
            // Büyük harfler yeni; "Z" en çok ve hep gece.
            plays.extend((0..2 + i as i64).map(|n| play(id, 1 + n, if n % 2 == 0 { 23 } else { 3 })));
        }
        assert_eq!(ids(&plays, "tini:ozlenen"), "abcde");
        assert_eq!(ids(&plays, "tini:ay"), "ZYXWV");
        assert_eq!(ids(&plays, "tini:yeni"), "ZYXWV");
        assert_eq!(ids(&plays, "tini:gece"), "ZYXWV");
        assert_eq!(ids(&plays, "tini:bikilmayan"), "", "hiçbiri dört ayrı haftada dinlenmedi");
        assert_eq!(ids(&plays, "tini:yok"), "");
        for id in ["a", "b", "V", "W", "X"] {
            plays.extend((0..4).map(|week| play(id, 100 + week * 7, 12)));
        }
        assert_eq!(tracks(&plays, "tini:bikilmayan", NOW).len(), 5);
    }

    #[test]
    fn everything_is_new_at_first() {
        let plays = ["a", "b", "c", "d", "e"].into_iter();
        let mut plays = plays.flat_map(|id| [play(id, 3, 12), play(id, 2, 12)]).collect::<Vec<_>>();
        assert_eq!(ids(&plays, "tini:yeni"), "");
        plays.push(play("eski", 60, 12));
        assert_eq!(ids(&plays, "tini:yeni").len(), 5);
    }
}
