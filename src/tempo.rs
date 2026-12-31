//! Şarkının hızını ve tonunu değiştirir ("slowed", "nightcore" ya da yalnızca hız).
//!
//! İki basit parçadan oluşuyor:
//! - `Resampler` sesi bant gibi hızlı ya da yavaş oynatır: hız ve ton birlikte değişir.
//! - `Stretcher` tonu bozmadan uzatıp kısaltır: sesi ~58 ms'lik parçalara bölüp daha sık ya
//!   da seyrek aralıklarla üst üste ekler (WSOLA). Parçaların dalgaları ters düşüp birbirini
//!   söndürmesin diye her birini, bir öncekinin devamına en çok benzediği yerden alır.
//!
//! Hız `s`, ton `p` kat olacaksa önce `s / p` kat sıkıştırıp sonra `p` kat hızlı oynatıyoruz.
//! Ton hızı izliyorsa (`s == p`) ilk adım hiç gerekmiyor, ses kaliteden bir şey kaybetmiyor.

use std::f64::consts::PI;

/// Şarkı en az ve en çok bu kat hızda çalar.
pub const SPEEDS: [f32; 2] = [0.5, 2.0];
/// Ton en çok bir oktav oynar; 12 yarım ses.
pub const PITCH: f32 = 12.0;

/// Yarım ses sayısını frekans katına çevirir.
pub fn ratio(semitones: f32) -> f32 {
    (semitones / 12.0).exp2()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tempo {
    pub speed: f32,
    /// Frekanslar kaç katına çıksın?
    pub pitch: f32,
}

impl Tempo {
    pub const NORMAL: Self = Self { speed: 1.0, pitch: 1.0 };
}

/// Örnekler hep stereo: sol, sağ, sol, sağ…
pub struct Shaper {
    pub tempo: Tempo,
    stretcher: Option<Stretcher>,
    resampler: Option<Resampler>,
    middle: Vec<f32>,
    /// Alınan ve verilen kare sayısı.
    fed: u64,
    made: u64,
}

impl Shaper {
    pub fn new(tempo: Tempo) -> Self {
        let near = |a: f32, b: f32| (a / b - 1.0).abs() < 0.001;
        let stretch = !near(tempo.speed, tempo.pitch);
        Self {
            tempo,
            stretcher: stretch.then(|| Stretcher::new(f64::from(tempo.speed / tempo.pitch))),
            resampler: (!near(tempo.pitch, 1.0)).then(|| Resampler::new(f64::from(tempo.pitch))),
            middle: Vec::new(),
            fed: 0,
            made: 0,
        }
    }

    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let before = out.len();
        self.fed += input.len() as u64 / 2;
        match (&mut self.stretcher, &mut self.resampler) {
            (None, None) => out.extend_from_slice(input),
            (Some(stretcher), None) => stretcher.process(input, out),
            (None, Some(resampler)) => resampler.process(input, out),
            (Some(stretcher), Some(resampler)) => {
                self.middle.clear();
                stretcher.process(input, &mut self.middle);
                resampler.process(&self.middle, out);
            }
        }
        self.made += (out.len() - before) as u64 / 2;
    }

    /// Şarkı bitti; içeride bekleyen son parçayı da verir.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        let mut tail = Vec::new();
        if let Some(stretcher) = &mut self.stretcher {
            stretcher.finish(&mut tail);
        }
        match &mut self.resampler {
            Some(resampler) => {
                resampler.process(&tail, out);
                resampler.finish(out);
            }
            None => out.append(&mut tail),
        }
    }

    /// Verilen seslerin çıkmamış olanları kaç kare tutacak?
    pub fn waiting(&self) -> u64 {
        ((self.fed as f64 / f64::from(self.tempo.speed)) as u64).saturating_sub(self.made)
    }
}

/// Sesi `step` kat hızlı okur; örneklerin arasına düşen yerleri çevresindeki 32 örnekten
/// hesaplar (pencerelenmiş sinc). Yalnızca en yakın iki örneği karıştırsaydık tizler boğulurdu.
struct Resampler {
    step: f64,
    table: Vec<f32>,
    data: Vec<f32>,
    /// Sıradaki çıktının `data` içindeki yeri, kare olarak.
    at: f64,
}

impl Resampler {
    const HALF: usize = 16;
    /// İki örneğin arası bu kadar basamağa bölünmüş olarak hazır duruyor.
    const PHASES: usize = 512;

    fn new(step: f64) -> Self {
        // Hızlandırınca en tiz sesler sığmaz; önceden süzmezsek ıslık gibi geri dönerler.
        let cutoff = 0.96 * (1.0 / step).min(1.0);
        let mut table = Vec::with_capacity((Self::PHASES + 1) * 2 * Self::HALF);
        for phase in 0..=Self::PHASES {
            let between = phase as f64 / Self::PHASES as f64;
            let weights = (0..2 * Self::HALF).map(|i| {
                let x = i as f64 - (Self::HALF as f64 - 1.0) - between;
                let turn = PI * x / Self::HALF as f64;
                // Blackman penceresi: sonsuza uzayan sinc'i kenarlarda yumuşakça bitirir.
                let window = 0.42 + 0.5 * turn.cos() + 0.08 * (2.0 * turn).cos();
                let angle = PI * x * cutoff;
                let sinc = if angle.abs() < 1e-9 { 1.0 } else { angle.sin() / angle };
                if x.abs() >= Self::HALF as f64 { 0.0 } else { sinc * window }
            });
            let weights = weights.collect::<Vec<_>>();
            let sum = weights.iter().sum::<f64>();
            table.extend(weights.iter().map(|weight| (weight / sum) as f32));
        }
        // Baştaki sessizlik, ilk örneklerin de solunda komşusu olsun diye.
        let data = vec![0.0; (Self::HALF - 1) * 2];
        Self { step, table, data, at: (Self::HALF - 1) as f64 }
    }

    fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        const WIDTH: usize = 2 * Resampler::HALF;
        self.data.extend_from_slice(input);
        let frames = self.data.len() / 2;
        while self.at as usize + Self::HALF < frames {
            let whole = self.at as usize;
            let phase = (self.at - whole as f64) * Self::PHASES as f64;
            let (row, mix) = (phase as usize, phase.fract() as f32);
            let near = &self.table[row * WIDTH..][..WIDTH];
            let far = &self.table[(row + 1) * WIDTH..][..WIDTH];
            let from = (whole + 1 - Self::HALF) * 2;
            let samples = self.data[from..][..WIDTH * 2].as_chunks::<2>().0;
            let mut sum = [0.0f32; 2];
            for ((frame, near), far) in samples.iter().zip(near).zip(far) {
                let weight = near + (far - near) * mix;
                sum[0] += frame[0] * weight;
                sum[1] += frame[1] * weight;
            }
            out.extend_from_slice(&sum);
            self.at += self.step;
        }
        let used = (self.at as usize + 1).saturating_sub(Self::HALF).min(frames);
        self.data.drain(..used * 2);
        self.at -= used as f64;
    }

    fn finish(&mut self, out: &mut Vec<f32>) {
        self.process(&[0.0; Self::HALF * 2], out);
    }
}

/// Tonu bozmadan `factor` kat hızlandırır.
struct Stretcher {
    factor: f64,
    data: Vec<f32>,
    /// `data`nın aynısı ama tek kanal; benzerlik bunun üzerinde aranıyor.
    mono: Vec<f32>,
    /// `data`nın başının şarkıdaki yeri. Yerlerin hepsi kare olarak.
    base: i64,
    /// Sıradaki parça nereden alınmalı…
    target: f64,
    /// …ve bir önceki parçanın doğal devamı nerede?
    natural: i64,
    /// Önceki parçanın, sıradakiyle üst üste binecek ikinci yarısı.
    tail: Vec<f32>,
    fed: i64,
}

impl Stretcher {
    /// Bir parçanın yarısı; parçalar bu kadar arayla eklenir (~29 ms).
    const HOP: usize = 1280;
    /// Uygun yer bu kadar sağda ve solda aranır (~12 ms, en pes sesin yarım dalgası).
    const REACH: i64 = 512;

    fn new(factor: f64) -> Self {
        Self {
            factor,
            data: Vec::new(),
            mono: Vec::new(),
            base: 0,
            target: 0.0,
            natural: 0,
            tail: Vec::new(),
            fed: 0,
        }
    }

    fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.fed += input.len() as i64 / 2;
        self.take(input);
        self.run(out);
    }

    fn finish(&mut self, out: &mut Vec<f32>) {
        // Sonu sessizlikle doldurup kalan parçaları da çıkar, fazlasını at.
        self.take(&vec![0.0; (4 * Self::HOP + 2 * Self::REACH as usize) * 2]);
        let mut rest = Vec::new();
        let left = ((self.fed as f64 - self.target) / self.factor).max(0.0) as usize;
        self.run(&mut rest);
        rest.truncate(left * 2);
        out.append(&mut rest);
    }

    fn take(&mut self, input: &[f32]) {
        self.data.extend_from_slice(input);
        self.mono.extend(input.as_chunks::<2>().0.iter().map(|[left, right]| left + right));
    }

    fn run(&mut self, out: &mut Vec<f32>) {
        const HOP: usize = Stretcher::HOP;
        loop {
            let last = (self.target as i64 + Self::REACH).max(self.natural) + 2 * HOP as i64;
            if last > self.base + self.mono.len() as i64 {
                break;
            }
            let from = self.best_place();
            let piece = &self.data[(from - self.base) as usize * 2..][..HOP * 4];
            // Giren parça açılırken önceki kısılır; ikisinin toplamı her an 1.
            let rising = |i: usize| (0.5 - 0.5 * (PI * (i as f64 + 0.5) / HOP as f64).cos()) as f32;
            for i in 0..HOP {
                let up = rising(i);
                for side in [2 * i, 2 * i + 1] {
                    let old = self.tail.get(side).copied().unwrap_or(piece[side]);
                    out.push(old * (1.0 - up) + piece[side] * up);
                }
            }
            self.tail.clear();
            self.tail.extend_from_slice(&piece[HOP * 2..]);
            self.natural = from + HOP as i64;
            self.target += HOP as f64 * self.factor;

            let needed = self.natural.min(self.target as i64 - Self::REACH) - self.base;
            let used = needed.clamp(0, self.mono.len() as i64) as usize;
            self.data.drain(..used * 2);
            self.mono.drain(..used);
            self.base += used as i64;
        }
    }

    /// `target` çevresinde, önceki parçanın devamına en çok benzeyen yer.
    fn best_place(&self) -> i64 {
        if self.tail.is_empty() {
            return 0;
        }
        let model = &self.mono[(self.natural - self.base) as usize..][..Self::HOP];
        let alike = |from: i64, step: usize| {
            let piece = &self.mono[(from - self.base) as usize..][..Self::HOP];
            let (mut product, mut power) = (0.0f32, 1e-6f32);
            for i in (0..Self::HOP).step_by(step) {
                product += model[i] * piece[i];
                power += piece[i] * piece[i];
            }
            product / power.sqrt()
        };
        let best = |places: &mut dyn Iterator<Item = i64>, step: usize| {
            let scored = places.map(|from| (from, alike(from, step)));
            scored.max_by(|a, b| a.1.total_cmp(&b.1)).map_or(self.base, |(from, _)| from)
        };
        // Önce kabaca, dörder dörder; sonra bulunanın çevresinde tek tek.
        let middle = self.target as i64;
        let lowest = (middle - Self::REACH).max(self.base);
        let highest = middle + Self::REACH;
        let rough = best(&mut (lowest..=highest).step_by(4), 4);
        best(&mut ((rough - 3).max(lowest)..=(rough + 3).min(highest)), 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 44_100.0;

    fn tone(hz: f32, frames: usize) -> Vec<f32> {
        let wave = |i: usize| (std::f32::consts::TAU * hz * i as f32 / RATE).sin() * 0.5;
        (0..frames).flat_map(|i| [wave(i), wave(i)]).collect()
    }

    /// Motorun yaptığı gibi küçük paketlerle verir.
    fn shape(tempo: Tempo, input: &[f32]) -> Vec<f32> {
        let mut shaper = Shaper::new(tempo);
        let mut out = Vec::new();
        for packet in input.chunks(2048) {
            shaper.process(packet, &mut out);
        }
        shaper.finish(&mut out);
        out
    }

    /// Dalganın sıfırı yukarı doğru geçtiği yerleri sayarak frekansı bulur.
    fn pitch_of(sound: &[f32]) -> f32 {
        let left = sound.as_chunks::<2>().0.iter().map(|frame| frame[0]).collect::<Vec<_>>();
        let left = &left[4410..left.len() - 4410];
        let rises = left.windows(2).filter(|pair| pair[0] < 0.0 && pair[1] >= 0.0).count();
        rises as f32 * RATE / left.len() as f32
    }

    #[test]
    fn speed_and_pitch_change_separately() {
        let second = tone(440.0, 88_200);
        for (speed, pitch) in [(0.85, 0.85), (1.25, 1.25), (1.5, 1.0), (0.5, 1.0), (1.0, 1.5), (2.0, 0.5)] {
            let out = shape(Tempo { speed, pitch }, &second);
            let frames = out.len() as f32 / 2.0;
            let expected = 88_200.0 / speed;
            assert!((frames - expected).abs() < 40.0, "{speed}/{pitch}: {frames} kare, beklenen {expected}");
            let heard = pitch_of(&out);
            assert!((heard / (440.0 * pitch) - 1.0).abs() < 0.01, "{speed}/{pitch}: {heard} Hz");
        }
    }

    /// Parçalar birbirini söndürüyor ya da büyütüyor olsaydı ses dalgalanırdı.
    #[test]
    fn loudness_stays_steady() {
        for (speed, pitch) in [(0.7, 1.0), (1.3, 1.0), (0.8, 0.8), (1.0, 0.7)] {
            let out = shape(Tempo { speed, pitch }, &tone(220.0, 88_200));
            let middle = &out[8820..out.len() - 8820];
            for part in middle.as_chunks::<{ 2 * 882 }>().0 {
                let loudest = part.iter().fold(0.0f32, |max, x| max.max(x.abs()));
                assert!((0.44..0.56).contains(&loudest), "{speed}/{pitch}: {loudest}");
            }
        }
    }

    #[test]
    fn normal_tempo_changes_nothing() {
        let sound = tone(1000.0, 5000);
        assert_eq!(shape(Tempo::NORMAL, &sound), sound);
    }

    /// Hızlandırınca duyulmaz kalması gereken sesler geri katlanıp ıslık olmamalı.
    #[test]
    fn too_high_sounds_disappear() {
        let out = shape(Tempo { speed: 1.5, pitch: 1.5 }, &tone(18_000.0, 44_100));
        let loudest = out[4000..out.len() - 4000].iter().fold(0.0f32, |max, x| max.max(x.abs()));
        assert!(loudest < 0.01, "{loudest}");
    }

    /// Saat bunun üzerinden kuruluyor: verilen = çıkan + bekleyen.
    #[test]
    fn waiting_sound_is_counted() {
        let tempo = Tempo { speed: 1.25, pitch: 1.0 };
        let mut shaper = Shaper::new(tempo);
        let mut out = Vec::new();
        shaper.process(&tone(300.0, 44_100), &mut out);
        let total = out.len() as u64 / 2 + shaper.waiting();
        assert!(total.abs_diff(35_280) < 3, "{total}");
        assert!(shaper.waiting() < 6000, "{}", shaper.waiting());
    }

    /// Ses kartı beklemez: bir saniyelik ses, bir saniyenin çok altında hazırlanmalı.
    #[test]
    #[ignore = "süre ölçer"]
    fn is_fast_enough() {
        let sound = tone(440.0, 441_000);
        for (speed, pitch) in [(0.85, 0.85), (1.5, 1.0), (1.3, 0.9)] {
            let start = std::time::Instant::now();
            shape(Tempo { speed, pitch }, &sound);
            let share = start.elapsed().as_secs_f32() / 10.0 * 100.0;
            println!("{speed}/{pitch}: çekirdeğin %{share:.2}'si");
            assert!(share < 5.0);
        }
    }
}
