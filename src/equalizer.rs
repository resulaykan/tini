//! On bantlı ekolayzır: her bant, sesin bir bölgesini yükselten ya da alçaltan küçük bir süzgeç.
//!
//! Süzgeçler ses kartının callback'inde çalışır; ayar bu yüzden anında duyulur (tamponda
//! ~3 saniyelik ses bekliyor, daha önce uygulasaydık o kadar geç gelirdi).
//! Formüller: Robert Bristow-Johnson, "Audio EQ Cookbook" (peaking EQ).

use std::f64::consts::TAU;

/// Bantların ortası, Hz. Her biri bir öncekinin iki katı, yani bir oktav üstü.
pub const BANDS: [f32; 10] =
    [31.25, 62.5, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];
/// Bir bant en çok bu kadar desibel oynar.
pub const LIMIT: f32 = 12.0;
/// Süzgecin darlığı; bu değerde bir oktav genişliğinde.
const Q: f64 = 1.41;

/// Bantların desibel olarak yüksekliği.
pub type Gains = [f32; BANDS.len()];

pub const FLAT: Gains = [0.0; BANDS.len()];

pub const PRESETS: [(&str, Gains); 8] = [
    ("Düz", FLAT),
    ("Bas", [6.0, 5.5, 4.5, 2.5, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0]),
    ("Tiz", [0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 2.0, 3.5, 5.0, 5.5]),
    ("Vokal", [-3.0, -2.5, -1.5, 0.5, 2.5, 4.0, 4.0, 2.5, 0.5, -1.0]),
    ("Rock", [4.5, 3.5, 2.0, 0.5, -1.0, -1.0, 0.5, 2.5, 3.5, 4.0]),
    ("Pop", [-1.0, 0.5, 2.0, 3.0, 3.0, 2.0, 0.5, -0.5, 0.5, 1.0]),
    ("Elektronik", [5.0, 4.5, 2.0, 0.0, -1.5, 0.5, 0.5, 1.5, 3.5, 4.5]),
    ("Akustik", [3.0, 3.0, 2.0, 1.0, 1.0, 1.0, 2.0, 2.5, 2.5, 1.5]),
];

#[derive(Clone, Copy)]
struct Filter {
    b: [f64; 3],
    a: [f64; 2],
}

impl Filter {
    /// Ses dalgasını olduğu gibi geçiren süzgeç.
    const PASS: Self = Self { b: [1.0, 0.0, 0.0], a: [0.0, 0.0] };

    fn new(hz: f32, gain: f32, rate: f64) -> Self {
        // Örnekleme hızının yarısından yüksek ses zaten yok.
        if f64::from(hz) > rate * 0.45 {
            return Self::PASS;
        }
        let turn = TAU * f64::from(hz) / rate;
        let width = turn.sin() / (2.0 * Q);
        let height = 10f64.powf(f64::from(gain) / 40.0);
        let whole = 1.0 + width / height;
        Self {
            b: [1.0 + width * height, -2.0 * turn.cos(), 1.0 - width * height].map(|b| b / whole),
            a: [-2.0 * turn.cos(), 1.0 - width / height].map(|a| a / whole),
        }
    }

    /// Bu frekansı kaç desibel değiştiriyor?
    fn at(&self, hz: f32, rate: f64) -> f32 {
        let turn = TAU * f64::from(hz) / rate;
        let size = |[x, y, z]: [f64; 3]| {
            let real = x + y * turn.cos() + z * (2.0 * turn).cos();
            let imaginary = y * turn.sin() + z * (2.0 * turn).sin();
            real.hypot(imaginary)
        };
        (20.0 * (size(self.b) / size([1.0, self.a[0], self.a[1]])).log10()) as f32
    }
}

/// Bütün bantlar birlikte bu frekansı kaç desibel değiştiriyor? Eğri bununla çiziliyor.
pub fn response(gains: &Gains, hz: f32) -> f32 {
    const RATE: f64 = 44_100.0;
    let bands = BANDS.iter().zip(gains).filter(|(_, gain)| **gain != 0.0);
    bands.map(|(band, gain)| Filter::new(*band, *gain, RATE).at(hz, RATE)).sum()
}

/// Eğrinin tepesi. Sesi baştan bu kadar kısarsak yükselen bantlar cızırtı yapmaz.
pub fn headroom(gains: &Gains) -> f32 {
    let steps = 0..=120;
    let hz = steps.map(|i| 20.0 * 2f32.powf(i as f32 / 12.0));
    hz.map(|hz| response(gains, hz)).fold(0.0, f32::max)
}

/// Çalışan ekolayzır; ses kartının callback'i içinde durur.
pub struct Equalizer {
    rate: f64,
    now: Gains,
    filters: [Filter; BANDS.len()],
    /// Her süzgecin sol ve sağ kanal için hatırladıkları.
    memory: [[[f64; 2]; 2]; BANDS.len()],
    volume: f32,
    wanted_volume: f32,
}

impl Equalizer {
    pub fn new(rate: u32) -> Self {
        Self {
            rate: f64::from(rate),
            now: FLAT,
            filters: [Filter::PASS; BANDS.len()],
            memory: Default::default(),
            volume: 1.0,
            wanted_volume: 1.0,
        }
    }

    /// Her ses bloğunun (~10 ms) başında: istenen ayara biraz yaklaşır. Bir anda geçseydi
    /// "çıt" sesi duyulurdu.
    pub fn approach(&mut self, wanted: &Gains, headroom: f32) {
        const STEP: f32 = 1.0;
        for (i, wanted) in wanted.iter().enumerate() {
            let distance = wanted - self.now[i];
            if distance != 0.0 {
                self.now[i] += distance.clamp(-STEP, STEP);
                self.filters[i] = Filter::new(BANDS[i], self.now[i], self.rate);
            }
            // Sessizlikte sonsuza kadar küçülen sayılar işlemciyi yavaşlatıyor.
            let tiny = |x: &f64| x.abs() < 1e-15;
            if self.now[i] == 0.0 || self.memory[i].iter().flatten().all(tiny) {
                self.memory[i] = Default::default();
            }
        }
        self.wanted_volume = 10f32.powf(-headroom / 20.0);
    }

    pub fn apply(&mut self, frame: &mut [f32]) {
        self.volume += (self.wanted_volume - self.volume) * 0.002;
        for (channel, sample) in frame.iter_mut().enumerate().take(2) {
            let mut x = f64::from(*sample);
            for (i, Filter { b, a }) in self.filters.iter().enumerate() {
                if self.now[i] == 0.0 {
                    continue;
                }
                let [first, second] = &mut self.memory[i][channel];
                let y = b[0] * x + *first;
                *first = b[1] * x - a[0] * y + *second;
                *second = b[2] * x - a[1] * y;
                x = y;
            }
            *sample = x as f32 * self.volume;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bu frekansta bir ses verip çıkanın kaç desibel değiştiğini ölçer.
    fn measure(gains: &Gains, headroom: f32, hz: f32) -> f32 {
        let mut equalizer = Equalizer::new(44_100);
        let mut loudest = 0f32;
        for block in 0..200 {
            equalizer.approach(gains, headroom);
            for i in 0..441 {
                let t = (block * 441 + i) as f32 / 44_100.0;
                let sample = (std::f32::consts::TAU * hz * t).sin() * 0.1;
                let mut frame = [sample, sample];
                equalizer.apply(&mut frame);
                assert_eq!(frame[0], frame[1]);
                if block > 100 {
                    loudest = loudest.max(frame[0].abs());
                }
            }
        }
        20.0 * (loudest / 0.1).log10()
    }

    #[test]
    fn sound_follows_the_drawn_curve() {
        let gains = PRESETS[4].1;
        for hz in [40.0, 100.0, 700.0, 1000.0, 5000.0] {
            let (heard, drawn) = (measure(&gains, 0.0, hz), response(&gains, hz));
            assert!((heard - drawn).abs() < 0.2, "{hz} Hz: {heard} dB, eğride {drawn} dB");
        }
    }

    #[test]
    fn one_band_moves_only_its_own_region() {
        let mut gains = FLAT;
        gains[5] = 6.0;
        assert!((response(&gains, 1000.0) - 6.0).abs() < 0.01);
        assert!(response(&gains, 100.0).abs() < 0.2);
        assert!(response(&gains, 10_000.0).abs() < 0.2);
    }

    #[test]
    fn flat_changes_nothing() {
        assert_eq!(headroom(&FLAT), 0.0);
        let mut equalizer = Equalizer::new(48_000);
        equalizer.approach(&FLAT, 0.0);
        let mut frame = [0.3, -0.7];
        equalizer.apply(&mut frame);
        assert_eq!(frame, [0.3, -0.7]);
    }

    #[test]
    fn loud_presets_do_not_clip() {
        for (name, gains) in PRESETS {
            let headroom = headroom(&gains);
            for hz in [31.0, 62.0, 90.0, 1000.0, 3000.0, 12_000.0] {
                let level = measure(&gains, headroom, hz);
                assert!(level < 0.3, "{name}: {hz} Hz {level} dB");
            }
        }
    }
}
