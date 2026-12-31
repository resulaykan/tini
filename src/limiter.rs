//! Sesin tavanı: kısık şarkılar yükseltilince taşan tepeleri cızırtı olmadan bastırır.
//!
//! Ses kartı 1'den büyük örneği dümdüz kesiyor, bu da kulağa cızırtı gibi geliyor. Biz sesi
//! 2 ms geciktirip ileriye bakıyoruz: tepe gelmeden önce ses yumuşakça kısılmış oluyor.

/// İleriye bakılan kare sayısı.
const AHEAD: usize = 96;
const CEILING: f32 = 0.98;
/// Tepe geçtikten sonra ses, kare başına en çok bu kadar geri açılır (~150 ms'de tamamı).
const RELEASE: f32 = 1.0 / 6600.0;

pub struct Limiter {
    delayed: [[f32; 2]; AHEAD],
    /// Her karenin taşmaması için gereken kısma oranı.
    needed: [f32; AHEAD],
    /// Son karelerde istenen oranlar; ses bunların ortalaması kadar kısılır.
    wanted: [f32; AHEAD],
    sum: f32,
    last: f32,
    at: usize,
    /// Kısmayı gerektiren en son kareden bu yana geçen kare.
    calm: usize,
}

impl Limiter {
    pub fn new() -> Self {
        Self {
            delayed: [[0.0; 2]; AHEAD],
            needed: [1.0; AHEAD],
            wanted: [1.0; AHEAD],
            sum: AHEAD as f32,
            last: 1.0,
            at: 0,
            calm: AHEAD,
        }
    }

    pub fn apply(&mut self, frame: &mut [f32]) {
        let peak = frame[0].abs().max(frame[1].abs());
        let needed = if peak > CEILING { CEILING / peak } else { 1.0 };
        self.calm = if needed < 1.0 { 0 } else { self.calm.saturating_add(1) };
        let new = [frame[0], frame[1]];
        let old = std::mem::replace(&mut self.delayed[self.at], new);
        self.needed[self.at] = needed;

        // Çoğu zaman taşan bir şey yok; o zaman aramaya da gerek yok.
        let lowest = if self.calm < AHEAD {
            self.needed.iter().copied().fold(1.0, f32::min)
        } else {
            1.0
        };
        self.last = lowest.min(self.last + RELEASE);
        self.sum += self.last - self.wanted[self.at];
        self.wanted[self.at] = self.last;
        self.at = (self.at + 1) % AHEAD;
        if self.at == 0 {
            self.sum = self.wanted.iter().sum(); // toplama hataları birikmesin
        }
        let gain = self.sum / AHEAD as f32;
        (frame[0], frame[1]) = (old[0] * gain, old[1] * gain);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(limiter: &mut Limiter, input: impl Iterator<Item = f32>) -> Vec<f32> {
        let one = |sample: f32| {
            let mut frame = [sample, -sample];
            limiter.apply(&mut frame);
            assert_eq!(frame[0], -frame[1]);
            frame[0]
        };
        input.map(one).collect()
    }

    #[test]
    fn quiet_sound_passes_untouched() {
        let input = (0..1000).map(|i| (i as f32 * 0.1).sin() * 0.9).collect::<Vec<_>>();
        let out = run(&mut Limiter::new(), input.iter().copied());
        assert_eq!(out[AHEAD..], input[..1000 - AHEAD]);
    }

    #[test]
    fn nothing_goes_over_the_ceiling() {
        // Sessizlikten birden 2,5 katına çıkan, sonra tek bir tepesi olan ses.
        let wave = |i: usize| match i {
            5000 => 3.0,
            2000..4000 => (i as f32 * 0.05).sin() * 2.5,
            _ => (i as f32 * 0.05).sin() * 0.3,
        };
        let out = run(&mut Limiter::new(), (0..20_000).map(wave));
        assert!(out.iter().all(|x| x.abs() <= CEILING + 1e-4));
        // İş bitince ses eski düzeyine dönmeli.
        let end = out[19_000..].iter().fold(0.0f32, |max, x| max.max(x.abs()));
        assert!((end - 0.3).abs() < 0.001, "{end}");
    }
}
