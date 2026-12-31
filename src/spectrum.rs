//! Ses görselleştiricinin hesabı: o an çalan sesin hangi perdelerden oluştuğu.
//!
//! Ses dalgası, FFT (hızlı Fourier dönüşümü) ile frekanslarına ayrılıyor. Kulak perdeyi
//! katlarla duyduğu için çubuklar da frekansları katlayarak paylaşıyor: soldakiler birkaç
//! on Hz'i, sağdakiler binlerce Hz'i topluyor.

use std::f32::consts::TAU;

/// Tek seferde bakılan örnek sayısı; 44,1 kHz'de ~46 ms.
pub const SAMPLES: usize = 2048;
pub const BARS: usize = 48;
/// Çubukların kapsadığı aralık, Hz.
const RANGE: [f32; 2] = [40.0, 14_000.0];
/// Bu kadar desibelin altı boş, üstü dolu çubuk.
const LEVELS: [f32; 2] = [-62.0, -14.0];

pub struct Spectrum {
    /// Çubukların boyu, 0 ile 1 arası.
    pub bars: [f32; BARS],
    window: Vec<f32>,
    /// FFT'de kullanılan dönüşler; her karede yeniden hesaplanmasın.
    turns: Vec<[f32; 2]>,
}

impl Default for Spectrum {
    fn default() -> Self {
        let hann = |i: usize| 0.5 - 0.5 * (TAU * i as f32 / SAMPLES as f32).cos();
        let turn = |i: usize| {
            let (sin, cos) = (-TAU * i as f32 / SAMPLES as f32).sin_cos();
            [cos, sin]
        };
        Self {
            bars: [0.0; BARS],
            window: (0..SAMPLES).map(hann).collect(),
            turns: (0..SAMPLES / 2).map(turn).collect(),
        }
    }
}

impl Spectrum {
    /// Çubukları yeni sese doğru oynatır; ses yoksa düşerler. `passed`: son kareden bu yana
    /// geçen saniye. Daha oynayacaksa `true`.
    pub fn follow(&mut self, sound: Option<&[f32; SAMPLES]>, rate: f32, passed: f32) -> bool {
        let wanted = sound.map_or([0.0; BARS], |sound| self.measure(sound, rate));
        for (bar, wanted) in self.bars.iter_mut().zip(wanted) {
            // Yükselirken çevik, düşerken ağır: vuruşlar göze daha belirgin geliyor.
            let speed = if wanted > *bar { 32.0 } else { 9.0 };
            *bar += (wanted - *bar) * (1.0 - (-speed * passed).exp());
        }
        if sound.is_none() && self.bars.iter().all(|bar| *bar < 0.004) {
            self.bars = [0.0; BARS];
        }
        self.bars.iter().any(|bar| *bar > 0.0)
    }

    fn measure(&self, sound: &[f32; SAMPLES], rate: f32) -> [f32; BARS] {
        let mut data = sound.iter().zip(&self.window).map(|(x, w)| [x * w, 0.0]).collect::<Vec<_>>();
        self.transform(&mut data);
        let power = |bin: usize| data[bin][0].powi(2) + data[bin][1].powi(2);
        let edge = |i: usize| {
            let hz = RANGE[0] * (RANGE[1] / RANGE[0]).powf(i as f32 / BARS as f32);
            hz * SAMPLES as f32 / rate
        };
        std::array::from_fn(|i| {
            let (from, to) = (edge(i), edge(i + 1));
            // Peslerde bir çubuğa bir ölçüm bile düşmüyor; komşu ikisinin arasını al.
            let loudest = if to - from < 1.5 {
                let (at, mix) = (((from + to) / 2.0) as usize, ((from + to) / 2.0).fract());
                power(at) * (1.0 - mix) + power(at + 1) * mix
            } else {
                let bins = from.round() as usize..(to.round() as usize).min(SAMPLES / 2);
                bins.map(power).fold(0.0, f32::max)
            };
            // Tam seste bir dalganın FFT'deki boyu örnek sayısının dörtte biri.
            let level = 10.0 * (loudest / (SAMPLES as f32 / 4.0).powi(2)).max(1e-12).log10();
            // Müzikte tizler doğal olarak zayıf; sağ taraf hep boş kalmasın diye biraz destek.
            let level = level + 18.0 * i as f32 / BARS as f32;
            ((level - LEVELS[0]) / (LEVELS[1] - LEVELS[0])).clamp(0.0, 1.0)
        })
    }

    /// Yerinde FFT (Cooley-Tukey): önce sırayı karıştır, sonra ikişer ikişer birleştir.
    fn transform(&self, data: &mut [[f32; 2]]) {
        let bits = SAMPLES.trailing_zeros();
        for i in 0..SAMPLES {
            let mirrored = i.reverse_bits() >> (usize::BITS - bits);
            if i < mirrored {
                data.swap(i, mirrored);
            }
        }
        let mut half = 1;
        while half < SAMPLES {
            let stride = SAMPLES / (2 * half);
            for block in data.chunks_exact_mut(2 * half) {
                let (low, high) = block.split_at_mut(half);
                for (i, (a, b)) in low.iter_mut().zip(high).enumerate() {
                    let [cos, sin] = self.turns[i * stride];
                    let turned = [b[0] * cos - b[1] * sin, b[0] * sin + b[1] * cos];
                    (*a, *b) = (
                        [a[0] + turned[0], a[1] + turned[1]],
                        [a[0] - turned[0], a[1] - turned[1]],
                    );
                }
            }
            half *= 2;
        }
    }
}

/// Bu frekansın düştüğü çubuk.
#[cfg(test)]
fn bar_of(hz: f32) -> usize {
    ((hz / RANGE[0]).ln() / (RANGE[1] / RANGE[0]).ln() * BARS as f32) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, height: f32) -> [f32; SAMPLES] {
        std::array::from_fn(|i| (TAU * hz * i as f32 / 44_100.0).sin() * height)
    }

    #[test]
    fn a_tone_lights_its_own_bar() {
        for hz in [60.0, 220.0, 1000.0, 5000.0, 12_000.0] {
            let bars = Spectrum::default().measure(&tone(hz, 0.05), 44_100.0);
            let highest = (0..BARS).max_by(|a, b| bars[*a].total_cmp(&bars[*b])).unwrap();
            assert!(highest.abs_diff(bar_of(hz)) <= 1, "{hz} Hz: {highest}, beklenen {}", bar_of(hz));
        }
    }

    #[test]
    fn silence_and_rest_are_empty() {
        let mut spectrum = Spectrum::default();
        assert_eq!(spectrum.measure(&[0.0; SAMPLES], 44_100.0), [0.0; BARS]);
        assert!(spectrum.follow(Some(&tone(440.0, 0.8)), 44_100.0, 0.03));
        let mut frames = 0;
        while spectrum.follow(None, 44_100.0, 0.03) {
            frames += 1;
            assert!(frames < 60, "çubuklar inmedi");
        }
        assert_eq!(spectrum.bars, [0.0; BARS]);
    }
}
