//! Kullanıcının ayarları; `%LOCALAPPDATA%\Tini\ayarlar.json` içinde durur.
//!
//! Dosya yoksa, bozuksa ya da eski sürümden kalıp bir alanı eksikse o alan varsayılan
//! değerini alır; ayar dosyası yüzünden uygulama açılmamazlık etmez.

use std::fs;

use serde_json::{Value, json};

use crate::equalizer::{self, Gains};
use crate::alarm::Alarm;
use crate::player::Speaker;
use crate::tempo::{self, Tempo};
use crate::{memory, session};

const FILE: &str = "ayarlar.json";

/// Yumuşak geçiş en çok bu kadar saniye sürer.
pub const LONGEST_FADE: u32 = 12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Theme {
    /// Windows'un açık/koyu seçimini izler.
    Auto,
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Repeat {
    Off,
    All,
    One,
}

impl Repeat {
    /// Düğmeye her basışta gelen.
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub theme: Theme,
    /// `theme::ACCENTS` içindeki sırası.
    pub accent: usize,
    /// Üstteki ışık kapağın rengini alsın mı?
    pub glow: bool,
    /// Ekran kartıyla çiz.
    pub gpu: bool,
    /// 256 kbps (Premium). Kapalıysa 128.
    pub high_quality: bool,
    /// Sıra bitince benzer şarkılarla devam et.
    pub autoplay: bool,
    /// Çalınanları hesabın YouTube geçmişine işle.
    pub history: bool,
    pub repeat: Repeat,
    pub equalizer: bool,
    /// Ekolayzırın bantları; kapalıyken de hatırlanır.
    pub bands: Gains,
    /// Şarkılar arası yumuşak geçiş, saniye. 0: kapalı.
    pub crossfade: u32,
    /// Bütün şarkılar aynı ses düzeyinde çalsın.
    pub level: bool,
    /// Kaç kat hızda çalsın?
    pub speed: f32,
    /// Ton kaç yarım ses oynasın?
    pub pitch: f32,
    /// Plaktaki gibi, hızlanınca ses incelsin, yavaşlayınca kalınlaşsın.
    pub pitch_follows: bool,
    /// Oynatıcı sayfasında müzikle oynayan çubuklar.
    pub visualizer: bool,
    /// Ne dinlendiğini bu bilgisayarda say.
    pub stats: bool,
    /// Pencere kapatılınca saatin yanındaki simgede çalışmaya devam et.
    pub tray: bool,
    /// Çalan şarkıyı Discord profilinde göster…
    pub discord: bool,
    /// …kullanıcının Discord'da açtığı uygulamanın kimliğiyle.
    pub discord_app: String,
    pub small_sidebar: bool,
    pub volume: f32,
    /// Ses nereden çıksın? `None`: Windows'ta ne seçiliyse oradan.
    pub speaker: Option<Speaker>,
    pub alarm: Alarm,
    /// Yabancı sözlerin altında Türkçesi. Sözleri dışarıya gönderdiği için isteyen açar.
    pub translate: bool,
    /// Yazılırsa çeviri servisine de gider, günlük hak artar.
    pub translate_email: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::Auto,
            accent: 0,
            glow: true,
            gpu: false,
            high_quality: true,
            autoplay: true,
            history: true,
            repeat: Repeat::Off,
            equalizer: false,
            bands: equalizer::FLAT,
            crossfade: 0,
            level: true,
            speed: 1.0,
            pitch: 0.0,
            pitch_follows: false,
            visualizer: true,
            stats: true,
            tray: true,
            discord: false,
            discord_app: String::new(),
            small_sidebar: false,
            volume: 0.5,
            speaker: None,
            alarm: Alarm::default(),
            translate: false,
            translate_email: String::new(),
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        let text = fs::read_to_string(session::data_dir().join(FILE)).unwrap_or_default();
        Self::parse(&serde_json::from_str(&text).unwrap_or_default())
    }

    pub fn save(&self) {
        // Kaydedilemezse yapacak bir şey yok; ayar bu oturumda yine geçerli.
        let _ = memory::write(&session::data_dir(), FILE, &format!("{:#}\n", self.to_json()));
    }

    pub fn tempo(&self) -> Tempo {
        let follow = if self.pitch_follows { self.speed } else { 1.0 };
        Tempo { speed: self.speed, pitch: follow * tempo::ratio(self.pitch) }
    }

    fn parse(value: &Value) -> Self {
        let default = Self::default();
        let flag = |name: &str, default: bool| value[name].as_bool().unwrap_or(default);
        let volume = value["ses"].as_f64().map_or(default.volume, |v| v as f32);
        let mut bands = default.bands;
        for (band, saved) in bands.iter_mut().zip(value["bantlar"].as_array().into_iter().flatten()) {
            let limit = equalizer::LIMIT;
            *band = saved.as_f64().map_or(0.0, |gain| (gain as f32).clamp(-limit, limit));
        }
        let crossfade = value["yumusak_gecis"].as_u64().unwrap_or(0);
        let number = |name: &str, default: f32, [least, most]: [f32; 2]| {
            value[name].as_f64().map_or(default, |n| (n as f32).clamp(least, most))
        };
        Self {
            theme: match value["tema"].as_str() {
                Some("koyu") => Theme::Dark,
                Some("acik") => Theme::Light,
                _ => Theme::Auto,
            },
            accent: value["vurgu"].as_u64().map_or(default.accent, |i| i as usize),
            glow: flag("kapak_isigi", default.glow),
            gpu: flag("donanim_hizlandirma", default.gpu),
            high_quality: flag("yuksek_kalite", default.high_quality),
            autoplay: flag("otomatik_calma", default.autoplay),
            history: flag("dinleme_gecmisi", default.history),
            repeat: match value["tekrar"].as_str() {
                Some("hepsi") => Repeat::All,
                Some("tek") => Repeat::One,
                _ => Repeat::Off,
            },
            equalizer: flag("ekolayzir", default.equalizer),
            bands,
            crossfade: crossfade.min(u64::from(LONGEST_FADE)) as u32,
            level: flag("ses_esitleme", default.level),
            speed: number("hiz", default.speed, tempo::SPEEDS),
            pitch: number("ton", default.pitch, [-tempo::PITCH, tempo::PITCH]),
            pitch_follows: flag("ton_hizi_izler", default.pitch_follows),
            visualizer: flag("gorsellestirici", default.visualizer),
            stats: flag("istatistikler", default.stats),
            tray: flag("tepside_calis", default.tray),
            discord: flag("discord", default.discord),
            discord_app: value["discord_kimligi"].as_str().unwrap_or_default().to_owned(),
            small_sidebar: flag("dar_menu", default.small_sidebar),
            volume: volume.clamp(0.0, 1.0),
            speaker: value["ses_cikisi"]["kimlik"].as_str().map(|id| Speaker {
                id: id.to_owned(),
                name: value["ses_cikisi"]["ad"].as_str().unwrap_or("Seçilen aygıt").to_owned(),
            }),
            alarm: Alarm::parse(&value["alarm"]),
            translate: flag("soz_cevirisi", default.translate),
            translate_email: value["ceviri_epostasi"].as_str().unwrap_or_default().to_owned(),
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "tema": match self.theme {
                Theme::Auto => "otomatik",
                Theme::Dark => "koyu",
                Theme::Light => "acik",
            },
            "vurgu": self.accent,
            "kapak_isigi": self.glow,
            "donanim_hizlandirma": self.gpu,
            "yuksek_kalite": self.high_quality,
            "otomatik_calma": self.autoplay,
            "dinleme_gecmisi": self.history,
            "tekrar": match self.repeat {
                Repeat::Off => "kapali",
                Repeat::All => "hepsi",
                Repeat::One => "tek",
            },
            "ekolayzir": self.equalizer,
            "bantlar": self.bands,
            "yumusak_gecis": self.crossfade,
            "ses_esitleme": self.level,
            "hiz": self.speed,
            "ton": self.pitch,
            "ton_hizi_izler": self.pitch_follows,
            "gorsellestirici": self.visualizer,
            "istatistikler": self.stats,
            "tepside_calis": self.tray,
            "discord": self.discord,
            "discord_kimligi": self.discord_app,
            "dar_menu": self.small_sidebar,
            "ses": self.volume,
            "alarm": self.alarm.to_json(),
            "soz_cevirisi": self.translate,
            "ceviri_epostasi": self.translate_email,
            "ses_cikisi": self.speaker.as_ref().map(|s| json!({ "kimlik": s.id, "ad": s.name })),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_round_trip() {
        let settings = Settings {
            theme: Theme::Light,
            accent: 2,
            glow: false,
            gpu: true,
            high_quality: false,
            autoplay: false,
            history: false,
            repeat: Repeat::One,
            equalizer: true,
            bands: equalizer::PRESETS[1].1,
            crossfade: 5,
            level: false,
            speed: 0.85,
            pitch: -3.0,
            pitch_follows: true,
            visualizer: false,
            stats: false,
            tray: false,
            discord: true,
            discord_app: "123456789012345678".into(),
            small_sidebar: true,
            volume: 0.25,
            speaker: Some(Speaker { id: "wasapi:{0.0.0}".into(), name: "Kulaklık".into() }),
            alarm: Alarm { on: true, minute: 400, ..Alarm::default() },
            translate: true,
            translate_email: "deneme@example.com".into(),
        };
        assert_eq!(Settings::parse(&settings.to_json()), settings);
    }

    #[test]
    fn broken_files_fall_back_to_defaults() {
        assert_eq!(Settings::parse(&Value::Null), Settings::default());
        let odd = json!({
            "tema": 5, "ses": 9.0, "vurgu": "x", "otomatik_calma": false,
            "ses_cikisi": "x", "bantlar": [99, "x"], "yumusak_gecis": 500, "hiz": 0, "ton": "ince",
        });
        let mut bands = equalizer::FLAT;
        bands[0] = equalizer::LIMIT;
        let expected = Settings {
            volume: 1.0,
            autoplay: false,
            bands,
            crossfade: LONGEST_FADE,
            speed: tempo::SPEEDS[0],
            ..Settings::default()
        };
        assert_eq!(Settings::parse(&odd), expected);
    }

    #[test]
    fn pitch_can_follow_the_speed() {
        let slowed = Settings { speed: 0.8, pitch_follows: true, ..Settings::default() };
        assert_eq!(slowed.tempo(), Tempo { speed: 0.8, pitch: 0.8 });
        let higher = Settings { speed: 0.8, pitch: 12.0, ..Settings::default() };
        assert_eq!(higher.tempo(), Tempo { speed: 0.8, pitch: 2.0 });
        assert_eq!(Settings::default().tempo(), Tempo::NORMAL);
    }
}
