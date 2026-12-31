//! Bir şarkının ne kadar yüksek duyulduğunu ölçer (yayıncılıktaki ITU BS.1770 yöntemi).
//!
//! Tepelere bakmak yetmiyor: kulak, sürekli dolu olan sesi yüksek duyuyor. Bu yüzden ses
//! önce kulağın duyarlılığına benzeyen iki süzgeçten geçiyor, sonra 400 ms'lik parçaların
//! gücü ortalanıyor. Sessiz yerler ortalamayı düşürmesin diye sayılmıyor.

/// Bütün şarkıların getirileceği düzey, LUFS (0: en yüksek ses, -14: çoğu müzik servisi).
pub const TARGET: f32 = -14.0;
/// Bundan sessiz parçalar (LUFS) hiç hesaba katılmaz.
const SILENCE: f64 = -70.0;

/// Bir şarkı en çok bu kadar kısılır ya da yükseltilir, desibel.
const REACH: [f32; 2] = [-20.0, 9.0];

/// Bir şarkıyı `TARGET` düzeyine getiren kazanç.
pub struct Leveler {
    gain: f32,
    /// Yüksekliği bilinmiyorsa çalarken ölçülür ve ses saniyede en çok 1 desibel oynatılır.
    unknown: Option<Unknown>,
}

struct Unknown {
    meter: Meter,
    db: f32,
    wanted: f32,
    /// Son hesaptan bu yana dinlenen kare.
    since: usize,
    rate: f32,
}

impl Leveler {
    pub fn new(loudness: Option<f32>, rate: u32) -> Self {
        /// Bugünkü şarkıların çoğu bu civarda; ölçene kadar öyle varsayıyoruz.
        const USUAL: f32 = -9.0;
        let db = correction(loudness.unwrap_or(USUAL));
        let unknown = loudness.is_none().then(|| Unknown {
            meter: Meter::new(rate),
            db,
            wanted: db,
            since: 0,
            rate: rate as f32,
        });
        Self { gain: factor(db), unknown }
    }

    pub fn apply(&mut self, samples: &mut [f32]) {
        if let Some(unknown) = &mut self.unknown {
            self.gain = factor(unknown.follow(samples));
        }
        samples.iter_mut().for_each(|sample| *sample *= self.gain);
    }
}

impl Unknown {
    fn follow(&mut self, samples: &[f32]) -> f32 {
        self.meter.listen(samples);
        let frames = samples.len() / 2;
        self.since += frames;
        if self.since as f32 > self.rate {
            self.since = 0;
            // Giriş çoğu zaman sessiz; birkaç saniye dinlemeden karar verme.
            if self.meter.blocks.len() > 50 {
                self.wanted = self.meter.loudness().map_or(self.db, correction);
            }
        }
        let step = frames as f32 / self.rate;
        self.db += (self.wanted - self.db).clamp(-step, step);
        self.db
    }
}

fn correction(loudness: f32) -> f32 {
    (TARGET - loudness).clamp(REACH[0], REACH[1])
}

fn factor(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// İkinci dereceden süzgeç; katsayıları `[b0, b1, b2, a1, a2]`.
#[derive(Clone, Copy)]
struct Filter {
    by: [f64; 5],
    past: [[f64; 2]; 2],
}

impl Filter {
    fn apply(&mut self, side: usize, x: f64) -> f64 {
        let ([b0, b1, b2, a1, a2], past) = (self.by, &mut self.past[side]);
        let y = b0 * x + past[0];
        past[0] = b1 * x - a1 * y + past[1];
        past[1] = b2 * x - a2 * y;
        y
    }
}

pub struct Meter {
    filters: [Filter; 2],
    /// 100 ms'lik dilimler; dördü bir parça ediyor ve parçalar üst üste biniyor.
    slice: usize,
    count: usize,
    power: f64,
    recent: [f64; 4],
    slices: usize,
    /// Bütün parçaların gücü.
    blocks: Vec<f32>,
}

impl Meter {
    pub fn new(rate: u32) -> Self {
        let rate = f64::from(rate.max(8000));
        let zero = [[0.0; 2]; 2];
        // Başın yankısı: 1,7 kHz'in üstü 4 dB yükselir.
        let k = (std::f64::consts::PI * 1_681.974_450_955_533 / rate).tan();
        let (q, high) = (0.707_175_236_955_419_6, 10f64.powf(3.999_843_853_973_347 / 20.0));
        let middle = high.powf(0.499_666_774_154_541_6);
        let a0 = 1.0 + k / q + k * k;
        let head = [
            (high + middle * k / q + k * k) / a0,
            2.0 * (k * k - high) / a0,
            (high - middle * k / q + k * k) / a0,
            2.0 * (k * k - 1.0) / a0,
            (1.0 - k / q + k * k) / a0,
        ];
        // Kulak en pes sesleri zayıf duyar: 38 Hz'in altı kesilir.
        let k = (std::f64::consts::PI * 38.135_470_876_024_44 / rate).tan();
        let q = 0.500_327_037_323_877_3;
        let a0 = 1.0 + k / q + k * k;
        let low = [1.0, -2.0, 1.0, 2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0];
        Self {
            filters: [Filter { by: head, past: zero }, Filter { by: low, past: zero }],
            slice: (rate / 10.0) as usize,
            count: 0,
            power: 0.0,
            recent: [0.0; 4],
            slices: 0,
            blocks: Vec::new(),
        }
    }

    /// Stereo örnekleri ölçüme katar.
    pub fn listen(&mut self, samples: &[f32]) {
        for frame in samples.as_chunks::<2>().0 {
            for (side, sample) in frame.iter().enumerate() {
                let heard = self.filters[0].apply(side, f64::from(*sample));
                self.power += self.filters[1].apply(side, heard).powi(2);
            }
            self.count += 1;
            if self.count == self.slice {
                self.recent[self.slices % 4] = self.power / self.slice as f64;
                self.slices += 1;
                (self.count, self.power) = (0, 0.0);
                if self.slices >= 4 {
                    self.blocks.push((self.recent.iter().sum::<f64>() / 4.0) as f32);
                }
            }
        }
    }

    /// Şimdiye kadar dinlenenin yüksekliği, LUFS. Sessizlikten başka şey yoksa `None`.
    pub fn loudness(&self) -> Option<f32> {
        let mean_above = |least: f64| {
            let loud = self.blocks.iter().map(|b| f64::from(*b)).filter(|b| level(*b) > least);
            let (sum, count) = loud.fold((0.0, 0), |(sum, count), b| (sum + b, count + 1));
            (count > 0).then(|| level(sum / f64::from(count)))
        };
        // Şarkının kendi ortalamasından 10 birim sessiz yerler de sayılmıyor.
        mean_above(mean_above(SILENCE)? - 10.0).map(|loudness| loudness as f32)
    }
}

fn level(power: f64) -> f64 {
    10.0 * power.max(1e-12).log10() - 0.691
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolver::Source;

    fn tone(seconds: f32, height: f32) -> Vec<f32> {
        let wave = |i: u32| (std::f32::consts::TAU * 997.0 * i as f32 / 48_000.0).sin() * height;
        (0..(seconds * 48_000.0) as u32).flat_map(|i| [wave(i), wave(i)]).collect()
    }

    /// Standardın kendi örneği: 997 Hz, iki kanalda -23 dBFS → -23 LUFS.
    #[test]
    fn matches_the_standard() {
        let mut meter = Meter::new(48_000);
        assert_eq!(meter.loudness(), None);
        meter.listen(&tone(5.0, 10f32.powf(-23.0 / 20.0)));
        let heard = meter.loudness().unwrap();
        assert!((heard + 23.0).abs() < 0.1, "{heard}");
        // Araya giren sessizlik sonucu değiştirmemeli.
        meter.listen(&vec![0.0; 48_000 * 2 * 20]);
        let heard = meter.loudness().unwrap();
        assert!((heard + 23.0).abs() < 0.3, "{heard}");
    }

    #[test]
    fn songs_end_up_at_the_same_level() {
        let play = |known: Option<f32>, height: f32| {
            let mut leveler = Leveler::new(known, 48_000);
            let mut sound = tone(40.0, height);
            sound.chunks_mut(2048).for_each(|packet| leveler.apply(packet));
            let mut meter = Meter::new(48_000);
            meter.listen(&sound[sound.len() / 2..]);
            meter.loudness().unwrap()
        };
        let quiet = 10f32.powf(-20.0 / 20.0);
        let loud = 10f32.powf(-5.0 / 20.0);
        for heard in [play(Some(-20.0), quiet), play(Some(-5.0), loud), play(None, quiet), play(None, loud)] {
            assert!((heard - TARGET).abs() < 0.2, "{heard}");
        }
        // Neredeyse sessiz kayıtlar sonsuza kadar yükseltilmesin.
        assert_eq!(correction(-60.0), REACH[1]);
    }

    /// YouTube'un yazdığı değer neye göre? Gerçek sesi ölçüp karşılaştırır.
    #[test]
    #[ignore = "Premium girişi ister"]
    fn youtube_values_agree() {
        crate::solver::prepare(&crate::http_agent());
        written_values_agree(crate::session::Session::load(), Source::Direct, 6);
    }

    #[test]
    #[ignore = "internet ister"]
    fn guest_values_agree() {
        written_values_agree(None, Source::Guest, 3); // çok istek atınca robot sanıyor
    }

    fn written_values_agree(session: Option<crate::session::Session>, source: Source, count: usize) {
        let agent = crate::http_agent();
        let login = std::sync::Arc::new(crate::login::Keeper::new(session));
        let client = crate::api::Client::new(agent.clone(), login, true);
        let check = |id: &str| {
            let info = crate::resolver::resolve(id, &client, source).unwrap();
            assert_eq!(info.source, source, "{id}");
            let written = info.loudness;
            let download = crate::stream::Download::start(agent.clone(), info).unwrap();
            let measured = crate::player::measure(download.clone(), false).unwrap();
            let leveled = crate::player::measure(download, true).unwrap();
            println!("{id}: ölçülen {measured:.1} LUFS, YouTube {written:?}, eşitlenince {leveled:.1}");
            assert!(written.is_some_and(|written| (written - measured).abs() < 0.5));
            assert!((leveled - TARGET).abs() < 0.5);
        };
        std::thread::scope(|scope| {
            let ids = ["qe8Q7mjxjig", "4D7u5KF7SP8", "a5uQMwRMHcs", "hQfhk3VH8tE", "kJQP7kiw5Fk", "fJ9rUzIMcZQ"];
            for id in ids.into_iter().take(count) {
                scope.spawn(move || check(id));
            }
        });
    }
}
