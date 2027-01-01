//! Dinleme istatistikleri. Yalnızca bu bilgisayarda, `dinlenenler.jsonl` içinde durur.
//!
//! Her dinlenen şarkı dosyanın sonuna bir satır ekler; eskiler hiç değişmez. Sayfadaki
//! her şey (en çok dinlenenler, günler, yıl özeti) istenince bu satırlardan hesaplanır.

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
#[cfg(windows)]
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};

use crate::api::Track;
use crate::{alarm, memory, session};

pub const DAY: i64 = 24 * 60 * 60;
/// Listelerde gösterilen satır sayısı.
const TOP: usize = 10;
const MONTHS: [&str; 12] =
    ["Oca", "Şub", "Mar", "Nis", "May", "Haz", "Tem", "Ağu", "Eyl", "Eki", "Kas", "Ara"];
pub const WEEKDAYS: [&str; 7] = ["Pzt", "Sal", "Çar", "Per", "Cum", "Cmt", "Paz"];

/// Bir kez dinlenmiş şarkı.
#[derive(Clone, Debug, PartialEq)]
pub struct Play {
    /// 1970'ten beri, yerel saatle geçen saniye; böylece gün dinleyenin günü oluyor.
    pub at: i64,
    /// Kaç saniyesi dinlendi?
    pub seconds: u32,
    pub track: Track,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Period {
    /// Bugün dahil son günler.
    Days(u32),
    Year(i32),
    All,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub plays: usize,
    pub seconds: u64,
    pub songs: usize,
    pub artists: usize,
    pub top_songs: Vec<Ranked>,
    /// `track` sanatçının en çok dinlenen şarkısı; adı `name` içinde.
    pub top_artists: Vec<Ranked>,
    /// Günlere, aylara ya da yıllara göre dinlenen süre.
    pub bars: Vec<Bar>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ranked {
    pub name: String,
    pub track: Track,
    pub plays: usize,
    pub seconds: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    /// Altındaki kısa yazı ve üstüne gelince görünen tam adı.
    pub label: String,
    pub name: String,
    pub seconds: u64,
}

/// Bu kadar dinlenen şarkı sayılır: yarım dakika, kısa şarkıda yarısı.
pub fn counts(listened: f64, length: Option<u32>) -> bool {
    listened >= length.map_or(30.0, |length| (f64::from(length) / 2.0).min(30.0)).max(5.0)
}

/// Şu an, yerel saatle.
pub fn now() -> i64 {
    #[cfg(windows)]
    {
        // SAFETY: ikisi de yalnızca saati okuyor.
        let (local, utc) = unsafe { (GetLocalTime(), GetSystemTime()) };
        let seconds = |t: windows::Win32::Foundation::SYSTEMTIME| {
            day_number(i32::from(t.wYear), u32::from(t.wMonth), u32::from(t.wDay)) * DAY
                + i64::from(t.wHour) * 3600
                + i64::from(t.wMinute) * 60
        };
        let unix = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs());
        unix as i64 + seconds(local) - seconds(utc)
    }
    #[cfg(unix)]
    {
        let unix = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs()) as libc::time_t;
        let mut local: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: `unix` ve `local` geçerli işaretçiler; thread-safe `localtime_r`.
        unsafe { libc::localtime_r(&unix, &mut local) };
        unix as i64 + local.tm_gmtoff as i64
    }
}

fn file() -> PathBuf {
    session::data_dir().join("dinlenenler.jsonl")
}

pub fn add(play: &Play) -> io::Result<()> {
    let mut line = memory::track_json(&play.track);
    (line["zaman"], line["dinlenen"]) = (play.at.into(), play.seconds.into());
    fs::create_dir_all(session::data_dir())?;
    // Tek seferde yazılıyor ki yarım satır kalmasın.
    OpenOptions::new().create(true).append(true).open(file())?.write_all(format!("{line}\n").as_bytes())
}

pub fn load() -> Vec<Play> {
    fs::read_to_string(file()).unwrap_or_default().lines().filter_map(parse).collect()
}

pub fn clear() -> io::Result<()> {
    match fs::remove_file(file()) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn parse(line: &str) -> Option<Play> {
    let value = serde_json::from_str::<Value>(line).ok()?;
    Some(Play {
        at: value["zaman"].as_i64()?,
        seconds: u32::try_from(value["dinlenen"].as_u64()?).ok()?,
        track: memory::track(&value)?,
    })
}

/// Dinleme olan yıllar, en yenisi başta; bu yıl hep var.
pub fn years(plays: &[Play], now: i64) -> Vec<i32> {
    let mut years = plays.iter().map(|play| date(play.at).0).collect::<HashSet<_>>();
    years.insert(date(now).0);
    let mut years = years.into_iter().collect::<Vec<_>>();
    years.sort_unstable_by(|a, b| b.cmp(a));
    years
}

pub fn report(plays: &[Play], period: Period, now: i64) -> Report {
    let today = now.div_euclid(DAY);
    let inside = |play: &&Play| match period {
        Period::Days(count) => {
            let day = play.at.div_euclid(DAY);
            day <= today && day > today - i64::from(count)
        }
        Period::Year(year) => date(play.at).0 == year,
        Period::All => true,
    };
    let plays = plays.iter().filter(inside).collect::<Vec<_>>();
    let mut top_songs = rank(&plays, |track| track.id.clone(), |track| track.title.clone());
    let artist = |track: &Track| match &track.artist_id {
        Some(id) => id.clone(),
        None => track.artist.to_lowercase(),
    };
    let named = plays.iter().filter(|play| !play.track.artist.is_empty()).copied().collect::<Vec<_>>();
    let mut top_artists = rank(&named, artist, |track| track.artist.clone());
    // Şarkıda kaç kez açtığın, sanatçıda ne kadar dinlediğin belirleyici.
    top_songs.sort_by(|a, b| (b.plays, b.seconds, &a.name).cmp(&(a.plays, a.seconds, &b.name)));
    top_artists.sort_by(|a, b| (b.seconds, b.plays, &a.name).cmp(&(a.seconds, a.plays, &b.name)));
    let (songs, artists) = (top_songs.len(), top_artists.len());
    top_songs.truncate(TOP);
    top_artists.truncate(TOP);
    Report {
        plays: plays.len(),
        seconds: plays.iter().map(|play| u64::from(play.seconds)).sum(),
        songs,
        artists,
        top_songs,
        top_artists,
        bars: bars(&plays, period, now),
    }
}

/// Aynı anahtarı taşıyan dinlemeleri toplar.
fn rank(plays: &[&Play], key: impl Fn(&Track) -> String, name: impl Fn(&Track) -> String) -> Vec<Ranked> {
    let mut found = HashMap::<String, (Ranked, HashMap<&str, usize>)>::new();
    for play in plays {
        let new = || {
            let ranked = Ranked { name: name(&play.track), track: play.track.clone(), plays: 0, seconds: 0 };
            (ranked, HashMap::new())
        };
        let (ranked, songs) = found.entry(key(&play.track)).or_insert_with(new);
        ranked.plays += 1;
        ranked.seconds += u64::from(play.seconds);
        // "Tarkan" ile "Tarkan ve Ajda Pekkan" aynı kişinin; kısa olanı asıl adı.
        let name = name(&play.track);
        if name.chars().count() < ranked.name.chars().count() {
            ranked.name = name;
        }
        let count = songs.entry(&play.track.id).or_default();
        *count += 1;
        let count = *count;
        if songs.get(ranked.track.id.as_str()).is_none_or(|best| count > *best) || ranked.track.id == play.track.id {
            ranked.track = play.track.clone(); // en yeni kaydın kapağı ve adı geçerli
        }
    }
    found.into_values().map(|(ranked, _)| ranked).collect()
}

fn bars(plays: &[&Play], period: Period, now: i64) -> Vec<Bar> {
    let years = plays.iter().map(|play| date(play.at).0);
    let (first, last) = (years.clone().min(), years.max());
    let sum = |inside: &dyn Fn(&Play) -> bool| {
        plays.iter().filter(|play| inside(play)).map(|play| u64::from(play.seconds)).sum()
    };
    match (period, first.zip(last)) {
        (Period::Days(count), _) => {
            let today = now.div_euclid(DAY);
            let days = (0..i64::from(count)).rev().map(|ago| today - ago);
            let bar = |day: i64| {
                let (_, month, number) = date(day * DAY);
                let weekday = WEEKDAYS[alarm::weekday(day)];
                let short = format!("{number} {}", MONTHS[month as usize - 1]);
                let label = if count <= 7 { weekday.to_owned() } else { short.clone() };
                let seconds = sum(&|play| play.at.div_euclid(DAY) == day);
                Bar { label, name: format!("{short}, {weekday}"), seconds }
            };
            days.map(bar).collect()
        }
        (Period::All, Some((first, last))) if first != last => {
            let bar = |year: i32| Bar {
                label: year.to_string(),
                name: year.to_string(),
                seconds: sum(&|play| date(play.at).0 == year),
            };
            (first..=last).map(bar).collect()
        }
        (_, years) => {
            let year = match period {
                Period::Year(year) => year,
                _ => years.map_or(date(now).0, |(first, _)| first),
            };
            let bar = |(month, name): (u32, &str)| Bar {
                label: name.to_owned(),
                name: format!("{name} {year}"),
                seconds: sum(&|play| {
                    let (its_year, its_month, _) = date(play.at);
                    (its_year, its_month) == (year, month)
                }),
            };
            (1..).zip(MONTHS).map(bar).collect()
        }
    }
}

/// 1 Ocak 1970'ten bu güne kaç gün var? (Howard Hinnant'ın takvim hesabı: yıl marttan
/// başlatılınca artık gün sona düşüyor, ayların uzunluğu düzgün bir sıraya giriyor.)
#[cfg(any(windows, test))]
fn day_number(year: i32, month: u32, day: u32) -> i64 {
    let year = i64::from(year) - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let in_era = year.rem_euclid(400);
    let in_year = (153 * ((i64::from(month) + 9) % 12) + 2) / 5 + i64::from(day) - 1;
    era * 146_097 + in_era * 365 + in_era / 4 - in_era / 100 + in_year - 719_468
}

/// `day_number`ın tersi: yıl, ay, gün.
fn date(at: i64) -> (i32, u32, u32) {
    let days = at.div_euclid(DAY) + 719_468;
    let era = days.div_euclid(146_097);
    let in_era = days.rem_euclid(146_097);
    let year = (in_era - in_era / 1460 + in_era / 36_524 - in_era / 146_096) / 365;
    let in_year = in_era - (365 * year + year / 4 - year / 100);
    let shifted = (5 * in_year + 2) / 153;
    let day = in_year - (153 * shifted + 2) / 5 + 1;
    let month = (shifted + 2) % 12 + 1;
    ((year + era * 400 + i64::from(month <= 2)) as i32, month as u32, day as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(when: (i32, u32, u32), id: &str, artist: &str, seconds: u32) -> Play {
        let track = Track {
            id: id.into(),
            title: format!("Şarkı {id}"),
            artist: artist.into(),
            artist_id: artist.starts_with("Tarkan").then(|| "UC-tarkan".into()),
            ..Track::default()
        };
        Play { at: day_number(when.0, when.1, when.2) * DAY + 3600, seconds, track }
    }

    #[test]
    fn calendar_works() {
        assert_eq!(day_number(1970, 1, 1), 0);
        assert_eq!(day_number(2026, 12, 30), 20_817);
        for day in (-800..80_000).step_by(17) {
            let (year, month, number) = date(day * DAY + 5);
            assert_eq!(day_number(year, month, number), day);
        }
        assert_eq!(date(day_number(2028, 2, 29) * DAY), (2028, 2, 29));
        // Yerel saat, evrensel saatten en çok 14 saat uzak olabilir.
        let unix = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
        assert!((now() - unix).abs() <= 14 * 3600);
    }

    #[test]
    fn half_a_minute_counts() {
        assert!(!counts(29.0, Some(200)) && counts(30.0, Some(200)));
        assert!(counts(21.0, Some(40)) && !counts(19.0, Some(40)));
        assert!(!counts(12.0, None) && !counts(1.0, Some(0)));
    }

    #[test]
    fn report_ranks_and_groups() {
        let today = (2026, 12, 30);
        let now = day_number(2026, 12, 30) * DAY + 20 * 3600;
        let plays = [
            play((2025, 5, 1), "eski", "Duman", 300),
            play((2026, 1, 9), "a", "Tarkan ve Ajda Pekkan", 200),
            play((2026, 12, 24), "a", "Tarkan ve Ajda Pekkan", 100),
            play(today, "a", "Tarkan ve Ajda Pekkan", 100),
            play(today, "b", "Tarkan", 50),
            play(today, "c", "Duman", 220),
        ];
        let week = report(&plays, Period::Days(7), now);
        assert_eq!((week.plays, week.seconds, week.songs, week.artists), (4, 470, 3, 2));
        assert_eq!(week.top_songs[0].track.id, "a");
        let names = week.top_artists.iter().map(|a| (a.name.as_str(), a.seconds, a.track.id.as_str()));
        assert_eq!(names.collect::<Vec<_>>(), [("Tarkan", 250, "a"), ("Duman", 220, "c")]);
        assert_eq!(week.bars.len(), 7);
        assert_eq!((week.bars[0].seconds, week.bars[6].seconds), (100, 370));
        assert_eq!((week.bars[6].label.as_str(), week.bars[6].name.as_str()), ("Çar", "30 Ara, Çar"));

        let year = report(&plays, Period::Year(2026), now);
        assert_eq!((year.plays, year.bars.len()), (5, 12));
        assert_eq!((year.bars[0].seconds, year.bars[11].seconds), (200, 470));
        let all = report(&plays, Period::All, now);
        assert_eq!(all.bars.iter().map(|bar| bar.seconds).collect::<Vec<_>>(), [300, 670]);
        assert_eq!(years(&plays, now), [2026, 2025]);
        assert_eq!(report(&[], Period::All, now).bars.len(), 12);
    }

    #[test]
    fn lines_survive_a_round_trip() {
        let play = play((2026, 3, 4), "x", "Sezen Aksu", 91);
        let mut line = memory::track_json(&play.track);
        (line["zaman"], line["dinlenen"]) = (play.at.into(), play.seconds.into());
        assert_eq!(parse(&line.to_string()), Some(play));
        assert_eq!(parse("{\"zaman\": 5"), None);
    }
}
