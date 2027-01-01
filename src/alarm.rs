//! Müzikle uyanma: seçilen saatte müzik kısık başlar, ağır ağır açılır.
//!
//! Burada alarmın kendisi ve Windows'tan istedikleri var; çaldığında olanlar `app/waking.rs`'te.

use serde_json::{Value, json};
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_FILENAME, SND_LOOP, SND_NODEFAULT};
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
use windows::core::{HSTRING, PCWSTR};

use crate::api::{Playlist, Track};
use crate::memory;
use crate::stats::DAY;

/// Neyle uyanılacağı.
#[derive(Clone, Debug, PartialEq)]
pub enum Wake {
    /// Sırada kalınan yerden.
    Queue,
    Song(Track),
    /// Karışık çalınır ki her sabah aynı şarkı olmasın.
    List(Playlist),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Alarm {
    pub on: bool,
    /// Günün kaçıncı dakikası?
    pub minute: u32,
    /// Pazartesiden başlayarak; hiçbiri seçili değilse yalnızca bir kez çalar.
    pub days: [bool; 7],
    pub volume: f32,
    pub wake: Wake,
    /// Çalacağı an, `stats::now` ile aynı saatle. Bilgisayar o sırada kapalıysa kaçırıldığı
    /// buradan anlaşılıyor.
    pub at: i64,
}

impl Default for Alarm {
    fn default() -> Self {
        Self { on: false, minute: 7 * 60 + 30, days: [false; 7], volume: 0.5, wake: Wake::Queue, at: 0 }
    }
}

impl Alarm {
    pub fn repeats(&self) -> bool {
        self.days.contains(&true)
    }

    /// `now`dan sonra çalacağı ilk an.
    pub fn next(&self, now: i64) -> i64 {
        let today = now.div_euclid(DAY);
        let at = |day: i64| day * DAY + i64::from(self.minute) * 60;
        let fits = |day: &i64| at(*day) > now && (!self.repeats() || self.days[weekday(*day)]);
        (today..=today + 7).find(fits).map_or(at(today + 1), at)
    }

    pub fn parse(value: &Value) -> Self {
        let default = Self::default();
        let mut days = default.days;
        for day in value["gunler"].as_array().into_iter().flatten().filter_map(Value::as_u64) {
            if let Some(day) = days.get_mut(day as usize) {
                *day = true;
            }
        }
        let list = |value: &Value| {
            let text = |name: &str| value[name].as_str().map(str::to_owned);
            Some(Playlist {
                id: text("id").filter(|id| !id.is_empty())?,
                title: text("ad")?,
                subtitle: text("aciklama").unwrap_or_default(),
                thumb: text("kapak"),
                ..Playlist::default()
            })
        };
        let song = memory::track(&value["sarki"]).map(Wake::Song);
        Self {
            on: value["acik"].as_bool().unwrap_or(default.on),
            minute: value["dakika"].as_u64().map_or(default.minute, |minute| minute.min(24 * 60 - 1) as u32),
            days,
            volume: value["ses"].as_f64().map_or(default.volume, |v| (v as f32).clamp(0.05, 1.0)),
            wake: song.or_else(|| list(&value["liste"]).map(Wake::List)).unwrap_or(default.wake),
            at: value["vakti"].as_i64().unwrap_or(default.at),
        }
    }

    pub fn to_json(&self) -> Value {
        let days = (0..7).filter(|day| self.days[*day]).collect::<Vec<_>>();
        let mut value = json!({
            "acik": self.on,
            "dakika": self.minute,
            "gunler": days,
            "ses": self.volume,
            "vakti": self.at,
        });
        match &self.wake {
            Wake::Queue => {}
            Wake::Song(track) => value["sarki"] = memory::track_json(track),
            Wake::List(list) => {
                value["liste"] = json!({
                    "id": list.id,
                    "ad": list.title,
                    "aciklama": list.subtitle,
                    "kapak": list.thumb,
                });
            }
        }
        value
    }
}

/// Haftanın günü; pazartesi 0. (1 Ocak 1970 perşembeydi.)
pub fn weekday(day: i64) -> usize {
    (day + 3).rem_euclid(7) as usize
}

/// Bilgisayar kendiliğinden uykuya geçmesin (ekran kapanabilir). Çağıran thread yaşadıkça geçerli.
pub fn keep_awake(on: bool) {
    let state = if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS };
    // SAFETY: yalnızca bu thread'in isteğini değiştiriyor.
    unsafe { SetThreadExecutionState(state) };
}

/// Müzik gelmezse (internet kopmuşsa) çalan, Windows'un kendi alarm sesi.
pub fn ring_backup(on: bool) -> bool {
    let folder = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let path = HSTRING::from(format!(r"{folder}\Media\Alarm01.wav"));
    let flags = SND_FILENAME | SND_ASYNC | SND_LOOP | SND_NODEFAULT;
    // SAFETY: yazı çağrı boyunca yaşıyor; `null` çalanı susturuyor.
    unsafe {
        match on {
            true => PlaySoundW(&path, None, flags).as_bool(),
            false => PlaySoundW(PCWSTR::null(), None, SND_ASYNC).as_bool(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 20 817. gün: 30 Aralık 2026, çarşamba.
    const TODAY: i64 = 20_817 * DAY;

    #[test]
    fn next_ring_is_in_the_future() {
        let once = Alarm { on: true, ..Alarm::default() };
        let half_past_seven = 7 * 3600 + 30 * 60;
        assert_eq!(weekday(20_817), 2);
        assert_eq!(once.next(TODAY + 3600), TODAY + half_past_seven);
        assert_eq!(once.next(TODAY + half_past_seven), TODAY + DAY + half_past_seven);
        // Yalnızca pazartesi ve çarşamba.
        let mut some = once.clone();
        (some.days[0], some.days[2]) = (true, true);
        assert_eq!(some.next(TODAY), TODAY + half_past_seven);
        assert_eq!(some.next(TODAY + 9 * 3600), TODAY + 5 * DAY + half_past_seven);
        // Yalnızca bugünün günü seçiliyse ve saati geçtiyse haftaya.
        let mut weekly = once;
        weekly.days[2] = true;
        assert_eq!(weekly.next(TODAY + 9 * 3600), TODAY + 7 * DAY + half_past_seven);
    }

    #[test]
    fn survives_a_round_trip() {
        let track = Track { id: "x".into(), title: "Şarkı".into(), artist: "Biri".into(), ..Track::default() };
        let list = Playlist { id: "VLPL1".into(), title: "Sabah".into(), ..Playlist::default() };
        for wake in [Wake::Queue, Wake::Song(track), Wake::List(list)] {
            let mut alarm = Alarm { on: true, minute: 405, volume: 0.25, at: 77, wake, ..Alarm::default() };
            (alarm.days[1], alarm.days[6]) = (true, true);
            assert_eq!(Alarm::parse(&alarm.to_json()), alarm);
        }
        assert_eq!(Alarm::parse(&Value::Null), Alarm::default());
        let odd = json!({ "dakika": 9999, "gunler": [9, "x"], "ses": -3, "sarki": {}, "liste": 5 });
        assert_eq!(Alarm::parse(&odd), Alarm { minute: 1439, volume: 0.05, ..Alarm::default() });
    }
}
