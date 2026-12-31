//! Ses motoru. Üç thread birlikte çalışır:
//!
//! ```text
//! indirici ──bayt──▶ çözücü (Engine) ──örnek──▶ Ring ──▶ ses kartı callback'i
//! ```
//!
//! Callback'i Windows her ~10 ms'de bir çağırır ve asla beklememesi gerekir; beklerse
//! ses çıtırdar. O yüzden orada kilit (Mutex) yok, yalnızca atomik değişkenler var.
//!
//! Çözülen ses Ring'e varana kadar sırayla şunlardan geçer; ayara göre hiçbiri de olmayabilir:
//! ses eşitleme (`loudness`), yumuşak geçiş, hız ve ton (`tempo`), tavan (`limiter`).
//!
//! Yumuşak geçişte iki şarkı aynı anda çözülüp `Ring`den önce karıştırılır. Ring'de ~3
//! saniyelik ses beklediği için motor yeni şarkıya kulaktan önce varır: `Fade::starts_at`
//! duyulana kadar arayüz eskisini göstermeye devam eder.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use symphonia::core::codecs::audio::AudioDecoder;
use symphonia::core::errors::Error as DecodeError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::units::{Time, TimeBase};

use crate::equalizer::{self, Equalizer, Gains};
use crate::limiter::Limiter;
use crate::loudness::Leveler;
use crate::resolver::StreamInfo;
use crate::spectrum;
use crate::stream::Download;
use crate::tempo::{Shaper, Tempo};

/// Sesin çıktığı aygıt: Windows'un verdiği kimlik ve adı.
#[derive(Clone, Debug, PartialEq)]
pub struct Speaker {
    pub id: String,
    pub name: String,
}

/// Bağlı çıkış aygıtları, ada göre sıralı. Windows'a sormak zaman alabiliyor; arka planda çağır.
pub fn speakers() -> Vec<Speaker> {
    let all = cpal::default_host().devices().into_iter().flatten();
    let speaker = |device: cpal::Device| {
        let about = device.description().ok().filter(|about| about.direction() != Input)?;
        Some(Speaker { id: device.id().ok()?.to_string(), name: about.name().to_owned() })
    };
    use cpal::DeviceDirection::Input;
    let mut speakers = all.filter_map(speaker).collect::<Vec<_>>();
    speakers.sort_by(|a, b| a.name.cmp(&b.name));
    speakers
}

/// Seçilen aygıt bağlı mı? Bağlıysa kendisi.
fn find_speaker(id: &str) -> Option<cpal::Device> {
    cpal::default_host().device_by_id(&id.parse().ok()?)
}

#[derive(Debug)]
pub enum Event {
    Started,
    /// Yumuşak geçişle sıradakine geçildi; değeri onun yüklemesinin numarası.
    Crossed(u64),
    Finished,
    Failed(String),
}

enum Cmd {
    /// `from`: çalmaya bu saniyeden başlansın.
    Load { generation: u64, download: Arc<Download>, from: f64 },
    /// Çalan şarkı biterken buna yumuşakça geçilecek; `None` ise vazgeçildi.
    Follow(Option<Following>),
    Seek { generation: u64, secs: f64 },
    Shape(Shape),
    /// Ses bu kimlikli aygıttan çıksın; `None`: Windows'un seçtiğinden.
    Speaker(Option<String>),
    Stop,
    /// Yalnızca motoru uyandırır; duraklatma bilgisi `Shared` içinde.
    Wake,
}

struct Following {
    generation: u64,
    download: Arc<Download>,
    /// Geçişin saniye olarak uzunluğu.
    fade: f64,
}

/// Sesin çözüldükten sonra nasıl değiştirileceği.
#[derive(Clone, Copy, PartialEq)]
struct Shape {
    tempo: Tempo,
    /// Bütün şarkılar aynı düzeyde çalsın.
    level: bool,
}

/// Çalınan konum, ses kartının okuduğu örnek sayısından hesaplanır.
struct Clock {
    secs: f64,
    /// `secs` anına karşılık gelen Ring konumu. `u64::MAX`: konum donmuş.
    at: u64,
    samples_per_sec: f64,
    /// Ses kartının bir saniyesinde şarkının kaç saniyesi geçiyor?
    speed: f64,
}

struct Shared {
    ring: Ring,
    paused: AtomicBool,
    volume: AtomicU32,
    /// Uyku zamanlayıcının kısması; 1: hiç kısılmıyor.
    dim: AtomicU32,
    stream_dead: AtomicBool,
    /// Seçilen aygıt bağlı değil; ses şimdilik Windows'un seçtiğinden çıkıyor.
    astray: AtomicBool,
    clock: Mutex<Clock>,
    /// Ekolayzırın bantları ve sesin baştan ne kadar kısılacağı.
    bands: [AtomicU32; equalizer::BANDS.len()],
    headroom: AtomicU32,
}

impl Shared {
    fn position(&self) -> f64 {
        let clock = self.clock.lock().unwrap();
        let passed = self.ring.read.load(Ordering::Relaxed).saturating_sub(clock.at);
        clock.secs + passed as f64 / clock.samples_per_sec * clock.speed
    }
}

/// Arayüzün tuttuğu kumanda. Bütün metotları anında döner.
pub struct Player {
    tx: Sender<Cmd>,
    shared: Arc<Shared>,
    agent: ureq::Agent,
    download: Option<Arc<Download>>,
    /// Başı indirilmiş, tıklanmayı bekleyen şarkılar (adresleriyle); en yenisi sonda.
    prepared: Vec<(String, Arc<Download>)>,
    /// Motorun yumuşakça geçeceği şarkı: yüklemesinin numarası, adresi ve indirmesi.
    next: Option<(u64, String, Arc<Download>)>,
    shape: Shape,
    /// Çalan yüklemenin numarası…
    generation: u64,
    /// …ve şimdiye kadar verilmiş son numara.
    last_generation: u64,
}

/// Seçilen aygıt geri takıldı mı diye bu aralıkla bakılır.
const LOOK_AGAIN: Duration = Duration::from_secs(3);

/// Aynı anda en çok bu kadar şarkı hazır bekler.
const PREPARED: usize = 6;

impl Player {
    /// `on_event` motor thread'inden, olayın ait olduğu yüklemenin numarasıyla çağrılır.
    pub fn new(agent: ureq::Agent, on_event: impl Fn(u64, Event) + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            ring: Ring::new(1 << 18), // 44,1 kHz stereo için ~3 saniye, 1 MB
            paused: AtomicBool::new(false),
            volume: AtomicU32::new(0.5f32.to_bits()),
            dim: AtomicU32::new(1f32.to_bits()),
            stream_dead: AtomicBool::new(false),
            astray: AtomicBool::new(false),
            clock: Mutex::new(Clock { secs: 0.0, at: u64::MAX, samples_per_sec: 88_200.0, speed: 1.0 }),
            bands: Default::default(),
            headroom: AtomicU32::new(0),
        });
        let engine_shared = shared.clone();
        let shape = Shape { tempo: Tempo::NORMAL, level: false };
        thread::spawn(move || {
            Engine {
                shared: engine_shared,
                on_event: Box::new(on_event),
                speaker: None,
                look_again: None,
                output: None,
                song: None,
                next: None,
                fade: None,
                shape,
                shaper: Shaper::new(shape.tempo),
                limiter: Limiter::new(),
                raw: Vec::new(),
                drained: false,
                out: Vec::new(),
                out_from: 0,
                clock: (0.0, 0),
                quiet_since: None,
            }
            .run(rx);
        });
        Self {
            tx,
            shared,
            agent,
            download: None,
            prepared: Vec::new(),
            next: None,
            shape,
            generation: 0,
            last_generation: 0,
        }
    }

    /// Şarkının başını şimdiden indirir; `load` geldiğinde ağ beklenmez.
    pub fn prepare(&mut self, info: &StreamInfo) {
        let url = &info.urls[0];
        let waiting = self.next.as_ref().is_some_and(|(_, next, _)| next == url);
        if waiting || self.prepared.iter().any(|(ready, _)| ready == url) {
            return;
        }
        let Ok(download) = Download::start_head(self.agent.clone(), info.clone()) else { return };
        self.keep(url.clone(), download);
    }

    fn keep(&mut self, url: String, download: Arc<Download>) {
        self.prepared.push((url, download));
        if self.prepared.len() > PREPARED {
            self.prepared.remove(0).1.cancel();
        }
    }

    /// Hazırlanmışsa onu, değilse yeni başlatılmış indirmeyi verir.
    fn download(&mut self, info: StreamInfo) -> Result<Arc<Download>, String> {
        let ready = self.prepared.iter().position(|(url, _)| *url == info.urls[0]);
        let ready = ready.map(|at| self.prepared.remove(at).1);
        match ready.filter(|download| download.error().is_none()) {
            Some(download) => {
                download.resume();
                Ok(download)
            }
            None => Download::start(self.agent.clone(), info),
        }
    }

    fn new_generation(&mut self) -> u64 {
        self.last_generation += 1;
        self.last_generation
    }

    /// Yeni şarkıya geçer, `from` saniyesinden başlar. Yüklemenin numarasını döner.
    pub fn load(&mut self, info: StreamInfo, from: f64) -> Result<u64, String> {
        self.stop();
        self.freeze_clock(from);
        self.generation = self.new_generation();
        let download = self.download(info)?;
        self.download = Some(download.clone());
        self.shared.paused.store(false, Ordering::Relaxed);
        self.send(Cmd::Load { generation: self.generation, download, from });
        Ok(self.generation)
    }

    /// Çalan şarkının son `fade` saniyesinde buna yumuşakça geçilsin. Geçiş duyulunca
    /// `Event::Crossed` gelir; dönen numara onunla karşılaştırılır.
    pub fn line_up(&mut self, info: StreamInfo, fade: f64) -> Result<u64, String> {
        self.call_off();
        let url = info.urls[0].clone();
        let download = self.download(info)?;
        let generation = self.new_generation();
        self.next = Some((generation, url, download.clone()));
        self.send(Cmd::Follow(Some(Following { generation, download, fade })));
        Ok(generation)
    }

    /// Sıra değişti; `line_up` ile verilen şarkıya geçilmesin.
    pub fn call_off(&mut self) {
        if let Some((_, url, download)) = self.next.take() {
            self.keep(url, download); // belki yine istenir
            self.send(Cmd::Follow(None));
        }
    }

    /// `Event::Crossed` geldi: artık çalan, sıradaki.
    pub fn crossed(&mut self) {
        if let Some((generation, _, download)) = self.next.take() {
            self.generation = generation;
            self.download = Some(download);
        }
    }

    pub fn stop(&mut self) {
        // Motor ağdan veri bekliyor olabilir; iptal onu uyandırır, yoksa komutu göremez.
        if let Some(download) = self.download.take() {
            download.cancel();
        }
        self.call_off();
        self.freeze_clock(0.0);
        self.send(Cmd::Stop);
    }

    pub fn set_paused(&self, paused: bool) {
        self.shared.paused.store(paused, Ordering::Relaxed);
        self.send(Cmd::Wake);
    }

    pub fn seek(&self, secs: f64) {
        self.freeze_clock(secs);
        self.send(Cmd::Seek { generation: self.generation, secs });
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.shared.volume.load(Ordering::Relaxed))
    }

    pub fn set_volume(&self, volume: f32) {
        self.shared.volume.store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    /// Uyku zamanlayıcı bitmeden önce sesi ağır ağır kısar; 1: olduğu gibi.
    pub fn set_dim(&self, dim: f32) {
        self.shared.dim.store(dim.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    #[cfg(test)]
    pub fn dim(&self) -> f32 {
        f32::from_bits(self.shared.dim.load(Ordering::Relaxed))
    }

    /// Ses buradan çıksın; `None`: Windows'un seçtiği aygıttan. Çalan şarkı kesilmeden geçer.
    pub fn set_speaker(&self, speaker: Option<String>) {
        self.send(Cmd::Speaker(speaker));
    }

    /// Seçilen aygıt bağlı değil diye ses başka yerden mi çıkıyor?
    pub fn astray(&self) -> bool {
        self.shared.astray.load(Ordering::Relaxed)
    }

    /// Hız, ton ve ses eşitleme. Çalan şarkı bulunduğu yerden, yeni hâliyle sürer.
    pub fn set_shape(&mut self, tempo: Tempo, level: bool) {
        let shape = Shape { tempo, level };
        if self.shape != shape {
            self.shape = shape;
            self.send(Cmd::Shape(shape));
        }
    }

    /// Şu an duyulan ses (iki kanalın ortalaması) ve saniyedeki örnek sayısı; çalmıyorsa `None`.
    pub fn sound(&self) -> Option<([f32; spectrum::SAMPLES], f32)> {
        if self.shared.paused.load(Ordering::Relaxed) {
            return None;
        }
        let rate = self.shared.clock.lock().unwrap().samples_per_sec / 2.0;
        Some((self.shared.ring.peek()?, rate as f32))
    }

    pub fn set_equalizer(&self, gains: &Gains) {
        for (band, gain) in self.shared.bands.iter().zip(gains) {
            band.store(gain.to_bits(), Ordering::Relaxed);
        }
        self.shared.headroom.store(equalizer::headroom(gains).to_bits(), Ordering::Relaxed);
    }

    pub fn position(&self) -> f64 {
        self.shared.position()
    }

    /// Çalan şarkının adresini sunucu geri mi çevirdi?
    pub fn refused(&self) -> bool {
        self.download.as_ref().is_some_and(|d| d.refused())
    }

    pub fn downloaded(&self) -> f32 {
        self.download.as_ref().map_or(0.0, |d| d.progress())
    }

    /// Motor yeni konuma geçene kadar göstergede hedef konum dursun.
    fn freeze_clock(&self, secs: f64) {
        let mut clock = self.shared.clock.lock().unwrap();
        clock.secs = secs;
        clock.at = u64::MAX;
    }

    fn send(&self, cmd: Cmd) {
        // Motor ancak Player düşünce kapanır, o yüzden gönderim başarısız olamaz.
        let _ = self.tx.send(cmd);
    }
}

struct Output {
    stream: cpal::Stream,
    rate: u32,
    running: bool,
}

struct Song {
    generation: u64,
    download: Arc<Download>,
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    /// Ses eşitleme açıksa.
    leveler: Option<Leveler>,
    track_id: u32,
    time_base: Option<TimeBase>,
    rate: u32,
    /// Saniye olarak uzunluğu.
    length: Option<f64>,
    /// Çözülmüş ama henüz kullanılmamış stereo örnekler.
    pending: Vec<f32>,
    pending_from: usize,
    /// Şu saniyeden bu yana kullanılan kare (sol ve sağ örnek) sayısı.
    from: f64,
    used: u64,
    ended: bool,
    announced: bool,
}

/// Süren yumuşak geçiş. Giren şarkı `Engine::song`, çıkan burada.
struct Fade {
    old: Song,
    /// Kare olarak ne kadarı karıştırıldı, toplam ne kadar sürecek?
    done: u64,
    length: u64,
    /// Kullanıcının seçtiği uzunluk; geçiş geri alınırsa yeniden kurmak için.
    wanted: f64,
    /// Giren şarkının ilk örneğinin Ring'deki yeri. Kulağa ulaşınca `None` olur.
    starts_at: Option<u64>,
    /// Giren şarkı daha duyulmadan bozulduysa sebebi.
    broken: Option<String>,
}

enum Pump {
    Busy,
    Wait(Duration),
    Finished,
    Failed(String),
}

struct Engine {
    shared: Arc<Shared>,
    on_event: Box<dyn Fn(u64, Event) + Send>,
    /// Kullanıcının seçtiği aygıt; `None`: Windows'un seçtiği.
    speaker: Option<String>,
    /// Seçilen aygıt yok; geri takıldı mı diye bakılacak an.
    look_again: Option<Instant>,
    output: Option<Output>,
    song: Option<Song>,
    next: Option<Following>,
    fade: Option<Fade>,
    shape: Shape,
    shaper: Shaper,
    limiter: Limiter,
    /// `shaper`dan geçecek örnekler.
    raw: Vec<f32>,
    /// Şarkı bitti ve `shaper`da bekleyen son parça da alındı.
    drained: bool,
    /// Çalınmaya hazır ama henüz Ring'e sığmamış örnekler.
    out: Vec<f32>,
    out_from: usize,
    /// Saatin en son kurulduğu saniye ve Ring konumu.
    clock: (f64, u64),
    quiet_since: Option<Instant>,
}

impl Engine {
    fn run(mut self, rx: Receiver<Cmd>) {
        loop {
            self.keep_output_in_sync();
            let wait = match self.pump() {
                Pump::Busy => Duration::ZERO,
                Pump::Wait(time) => time,
                Pump::Finished => {
                    self.finish(Event::Finished);
                    Duration::ZERO
                }
                Pump::Failed(e) => {
                    self.finish(Event::Failed(e));
                    Duration::ZERO
                }
            };
            match rx.recv_timeout(wait) {
                Ok(cmd) => self.handle(cmd),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Wake => {}
            Cmd::Stop => self.clear(),
            // Karıştırma başladıysa geri dönülmez; uygulama `Crossed` gelince doğrusuna geçer.
            Cmd::Follow(next) => self.next = next,
            Cmd::Load { generation, download, from } => {
                self.clear();
                match Song::open(generation, download.clone(), self.shape.level) {
                    Ok(mut song) => {
                        // Oraya atlanamazsa baştan çalsın; hiç çalmamasından iyi.
                        let from = if from > 0.0 { song.seek(from).unwrap_or(0.0) } else { 0.0 };
                        self.song = Some(song);
                        self.start_clock(from);
                    }
                    Err(e) => {
                        // İndirme koptuysa asıl sebep o; "dosya tanınmadı" yanıltıcı olur.
                        let reason = download.error().unwrap_or(e);
                        (self.on_event)(generation, Event::Failed(reason));
                    }
                }
            }
            Cmd::Seek { generation, secs } => self.seek(generation, secs),
            Cmd::Shape(shape) if shape != self.shape => self.reshape(shape),
            Cmd::Shape(_) => {}
            Cmd::Speaker(speaker) if speaker != self.speaker => {
                self.speaker = speaker;
                self.look_again = None;
                self.shared.astray.store(false, Ordering::Relaxed);
                self.reopen_output();
            }
            Cmd::Speaker(_) => {}
        }
    }

    /// Ses akışını baştan açar. Bekleyen ses `Ring`de durduğu için şarkı kaldığı yerden sürer.
    fn reopen_output(&mut self) {
        if let Some(old) = self.output.take()
            && let Err(e) = self.ensure_output(old.rate)
        {
            self.finish(Event::Failed(e));
        }
    }

    fn seek(&mut self, generation: u64, secs: f64) {
        let unheard = |fade: &mut Fade| {
            fade.starts_at.is_some() && fade.old.generation == generation
        };
        if let Some(fade) = self.fade.take_if(unheard) {
            // Geçiş hazırlandı ama daha duyulmadı; eski şarkıya dön, sonra yine geçilir.
            let new = self.song.replace(fade.old);
            self.next = new.map(|new| Following {
                generation: new.generation,
                download: new.download,
                fade: fade.wanted,
            });
        }
        let Some(song) = self.song.as_mut().filter(|s| s.generation == generation) else {
            // Tam o anda sıradakine geçilmiş. Arayüz saati dondurmuştu, geri kur.
            return self.set_clock(self.clock.0, self.clock.1);
        };
        match song.seek(secs) {
            Ok(actual) => {
                self.fade = None;
                self.drop_sound();
                self.start_clock(actual);
            }
            Err(e) => self.finish(Event::Failed(e)),
        }
    }

    /// Ring'de saniyelerce ses bekliyor; değişiklik hemen duyulsun diye onu atıp şarkıyı
    /// kulağın bulunduğu yerden yeniden hazırlıyoruz.
    fn reshape(&mut self, shape: Shape) {
        let position = self.shared.position();
        let frozen = self.shared.clock.lock().unwrap().at == u64::MAX;
        self.shape = shape;
        let old = self.fade.as_mut().map(|fade| &mut fade.old);
        for song in self.song.iter_mut().chain(old) {
            song.set_level(shape.level);
        }
        let heard = match &self.fade {
            Some(fade) if fade.starts_at.is_some() => Some(fade.old.generation),
            _ => self.song.as_ref().map(|song| song.generation),
        };
        match heard {
            Some(generation) if !frozen => self.seek(generation, position),
            // Çalan bir şey yok ya da zaten başka yere atlanıyor; komutu kuyrukta.
            _ => self.renew_shaper(),
        }
    }

    fn renew_shaper(&mut self) {
        self.shaper = Shaper::new(self.shape.tempo);
        self.limiter = Limiter::new();
        self.drained = false;
    }

    /// Hazırlanmış ama duyulmamış bütün sesi atar.
    fn drop_sound(&mut self) {
        self.out.clear();
        self.out_from = 0;
        self.shared.ring.flush();
        self.renew_shaper();
    }

    /// Sıradaki sesi hazırlar ya da hazır olanı Ring'e iter.
    fn pump(&mut self) -> Pump {
        self.notice_switch();
        let ring = &self.shared.ring;
        let Some(song) = &mut self.song else {
            return Pump::Wait(Duration::from_millis(500));
        };
        if self.out_from < self.out.len() {
            let pushed = ring.push(&self.out[self.out_from..]);
            self.out_from += pushed;
            if pushed == 0 {
                // Tampon dolu. Geçiş yaklaşıyorsa duyulduğu anı kaçırmamak için sık bak.
                return Pump::Wait(Duration::from_millis(if self.fade.is_some() { 40 } else { 200 }));
            }
            if !song.announced {
                song.announced = true;
                (self.on_event)(song.generation, Event::Started);
            }
            return Pump::Busy;
        }
        self.begin_fade();
        match self.produce() {
            Ok(true) => Pump::Busy,
            Ok(false) => {
                let unheard = self.fade.as_ref().is_some_and(|fade| fade.starts_at.is_some());
                if unheard || !self.shared.ring.is_empty() {
                    return Pump::Wait(Duration::from_millis(30));
                }
                match self.fade.take().and_then(|fade| fade.broken) {
                    Some(e) => Pump::Failed(e),
                    None => Pump::Finished,
                }
            }
            Err(e) => Pump::Failed(e),
        }
    }

    /// Çalan şarkının sonuna gelindiyse ve sıradaki belliyse geçişi başlatır.
    fn begin_fade(&mut self) {
        let (Some(song), Some(next), None) = (&self.song, &self.next, &self.fade) else { return };
        // Kullanıcı kulağın duyduğu saniyeyi seçiyor. Kısacık şarkının tamamı geçiş olmasın.
        let longest = next.fade * f64::from(self.shape.tempo.speed);
        let longest = longest.min(song.length.unwrap_or(f64::MAX) / 3.0);
        let left = if song.is_over() { Some(0.0) } else { song.left() };
        let Some(left) = left.filter(|left| *left <= longest) else { return };
        if !next.download.has_head() {
            return; // yavaş internet yüzünden çalan şarkı da susmasın
        }
        let Some(next) = self.next.take() else { return };
        // Açılamazsa çalan şarkı sonuna kadar gider, uygulama sıradakini olağan yoldan açar.
        let Ok(mut new) = Song::open(next.generation, next.download, self.shape.level) else {
            return;
        };
        if new.rate != song.rate {
            return;
        }
        new.announced = true;
        let length = (left * f64::from(new.rate)) as u64;
        // `shaper`da bekleyen son sesler yeni şarkıdan önce çıkacak.
        let waiting = self.shaper.waiting() * 2;
        let starts_at = Some(self.shared.ring.write.load(Ordering::Relaxed) + waiting);
        self.drained = false;
        if let Some(old) = self.song.replace(new) {
            let wanted = next.fade;
            self.fade = Some(Fade { old, done: 0, length, wanted, starts_at, broken: None });
        }
    }

    /// `out`a sıradaki sesi son hâliyle koyar; şarkı bittiyse `false`.
    fn produce(&mut self) -> Result<bool, String> {
        self.out.clear();
        self.out_from = 0;
        self.raw.clear();
        let more = self.mix()?;
        if more {
            self.shaper.process(&self.raw, &mut self.out);
        } else if !self.drained {
            self.shaper.finish(&mut self.out);
            self.shaper = Shaper::new(self.shape.tempo);
            self.drained = true;
        }
        if self.shape.level {
            // Kısık şarkılar yükseltildi; tepeleri taşmasın.
            self.out.as_chunks_mut::<2>().0.iter_mut().for_each(|frame| self.limiter.apply(frame));
        }
        Ok(more || !self.out.is_empty())
    }

    /// `raw`a şarkının sıradaki örneklerini koyar, geçiş sürüyorsa iki şarkıyı karıştırarak.
    fn mix(&mut self) -> Result<bool, String> {
        let Some(song) = &mut self.song else { return Ok(false) };
        if let Some(fade) = self.fade.as_mut().filter(|fade| fade.done < fade.length) {
            if fade.broken.is_none() {
                fade.broken = song.fill().err();
            }
            // Eskisi son saniyesinde bozulduysa sesi erken biter, o kadar.
            let _ = fade.old.fill();
            let ready = [song.ready().len(), fade.old.ready().len()];
            let shorter = ready.into_iter().filter(|n| *n > 0).min().unwrap_or(2048) / 2;
            let frames = shorter.min((fade.length - fade.done) as usize);
            let t = |i: usize| (fade.done + i as u64) as f32 / fade.length as f32;
            blend(&mut self.raw, frames, fade.old.ready(), song.ready(), t);
            song.advance(frames);
            fade.old.advance(frames);
            fade.done += frames as u64;
            return Ok(true);
        }
        if self.fade.as_ref().is_some_and(|fade| fade.broken.is_some()) || !song.fill()? {
            return Ok(false);
        }
        let rate = song.rate;
        self.raw.extend_from_slice(song.ready());
        song.advance(self.raw.len() / 2);
        self.ensure_output(rate)?;
        Ok(true)
    }

    /// Giren şarkı kulağa ulaştıysa saati ona çevirir ve haber verir.
    fn notice_switch(&mut self) {
        let (Some(fade), Some(song)) = (&mut self.fade, &self.song) else { return };
        let heard = self.shared.ring.read.load(Ordering::Relaxed);
        let (old, new) = (fade.old.generation, song.generation);
        let started = fade.starts_at.take_if(|at| heard >= *at);
        if fade.starts_at.is_none() && fade.done >= fade.length && fade.broken.is_none() {
            self.fade = None;
        }
        if let Some(at) = started {
            self.set_clock(0.0, at);
            (self.on_event)(old, Event::Crossed(new));
        }
    }

    fn clear(&mut self) {
        (self.song, self.next, self.fade) = (None, None, None);
        self.drop_sound();
    }

    fn finish(&mut self, event: Event) {
        (self.next, self.fade) = (None, None);
        if let Some(song) = self.song.take() {
            (self.on_event)(song.generation, event);
        }
    }

    fn start_clock(&mut self, secs: f64) {
        self.set_clock(secs, self.shared.ring.write.load(Ordering::Relaxed));
    }

    fn set_clock(&mut self, secs: f64, at: u64) {
        self.clock = (secs, at);
        let mut clock = self.shared.clock.lock().unwrap();
        (clock.secs, clock.at) = (secs, at);
        clock.speed = f64::from(self.shape.tempo.speed);
    }

    /// Çalmıyorken ses akışını durdurur; açık kalırsa Windows uyku moduna geçemez.
    fn keep_output_in_sync(&mut self) {
        if self.shared.stream_dead.swap(false, Ordering::Relaxed) {
            self.reopen_output();
        }
        let audible = self.song.is_some() && !self.shared.paused.load(Ordering::Relaxed);
        if audible && self.look_again.is_some_and(|at| Instant::now() >= at) {
            self.look_again = Some(Instant::now() + LOOK_AGAIN);
            if self.speaker.as_deref().and_then(find_speaker).is_some() {
                self.reopen_output(); // geri takılmış
            }
        }

        let Some(output) = &mut self.output else { return };
        if audible {
            self.quiet_since = None;
            if !output.running {
                output.running = output.stream.play().is_ok();
            }
        } else if output.running {
            // Hemen durdurursak callback sesi yumuşakça kısmaya fırsat bulamaz.
            let since = *self.quiet_since.get_or_insert_with(Instant::now);
            if since.elapsed() > Duration::from_millis(300) {
                output.running = output.stream.pause().is_err();
            }
        }
    }

    fn ensure_output(&mut self, rate: u32) -> Result<(), String> {
        if self.output.as_ref().is_some_and(|o| o.rate == rate) {
            return Ok(());
        }
        self.output = None;
        let chosen = self.speaker.as_deref().and_then(find_speaker);
        self.look_again = match &chosen {
            None if self.speaker.is_some() => Some(Instant::now() + LOOK_AGAIN),
            _ => None,
        };
        // Seçilen aygıt yoksa ya da açılmıyorsa susmaktansa Windows'un seçtiğinden çalsın.
        let mut opened = chosen.map(|device| self.open_stream(&device, rate));
        let astray = self.speaker.is_some() && !matches!(opened, Some(Ok(_)));
        if opened.is_none() || astray {
            let device = cpal::default_host().default_output_device();
            opened = device.map(|device| self.open_stream(&device, rate));
        }
        let stream = opened.ok_or("Ses çıkış aygıtı bulunamadı")??;
        self.shared.astray.store(astray, Ordering::Relaxed);
        self.shared.clock.lock().unwrap().samples_per_sec = f64::from(rate) * 2.0;
        self.output = Some(Output { stream, rate, running: false });
        Ok(())
    }

    fn open_stream(&self, device: &cpal::Device, rate: u32) -> Result<cpal::Stream, String> {
        // Aygıt başka hızda çalışıyorsa dönüşümü Windows yapıyor.
        let config = cpal::StreamConfig {
            channels: 2,
            sample_rate: rate,
            buffer_size: cpal::BufferSize::Default,
        };

        let shared = self.shared.clone();
        let on_error = self.shared.clone();
        let mut gain = 0.0f32;
        let step = 1.0 / (rate as f32 * 0.015); // sesi 15 ms'de açıp kapatır
        let mut equalizer = Equalizer::new(rate);
        device
            .build_output_stream(
                config,
                move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    let paused = shared.paused.load(Ordering::Relaxed);
                    let read = |value: &AtomicU32| f32::from_bits(value.load(Ordering::Relaxed));
                    let volume = read(&shared.volume);
                    equalizer.approach(&shared.bands.each_ref().map(read), read(&shared.headroom));
                    // Kulak sesi doğrusal duymaz; kare alınca kaydırıcı daha doğal hissettiriyor.
                    let target = if paused { 0.0 } else { volume * volume * read(&shared.dim) };
                    shared.ring.drain(out, |frame| {
                        if paused && gain == 0.0 {
                            return false;
                        }
                        equalizer.apply(frame);
                        gain += (target - gain).clamp(-step, step);
                        frame.iter_mut().for_each(|s| *s *= gain);
                        true
                    });
                },
                move |e: cpal::Error| {
                    use cpal::ErrorKind::*;
                    if matches!(e.kind(), DeviceNotAvailable | StreamInvalidated | BackendError) {
                        on_error.stream_dead.store(true, Ordering::Relaxed);
                    }
                },
                None,
            )
            .map_err(|e| format!("Ses aygıtı açılamadı: {e}"))
    }
}

impl Song {
    fn open(generation: u64, download: Arc<Download>, level: bool) -> Result<Self, String> {
        let source = MediaSourceStream::new(Box::new(download.reader()), Default::default());
        let mut hint = Hint::new();
        hint.with_extension("m4a");
        let format = symphonia::default::get_probe()
            .probe(&hint, source, Default::default(), Default::default())
            .map_err(|e| format!("Ses dosyası açılamadı: {e}"))?;

        let track = format.default_track(TrackType::Audio).ok_or("Dosyada ses yok")?;
        let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or("Dosyada ses yok")?;
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(params, &Default::default())
            .map_err(|e| format!("Ses biçimi desteklenmiyor: {e}"))?;

        let length = track.time_base.zip(track.duration);
        let length = length.and_then(|(base, length)| base.calc_duration(length));
        let mut song = Self {
            generation,
            download,
            leveler: None,
            rate: params.sample_rate.unwrap_or(0),
            length: length.map(|time| time.as_secs_f64()).filter(|secs| *secs > 0.0),
            from: 0.0,
            used: 0,
            track_id: track.id,
            time_base: track.time_base,
            decoder,
            format,
            pending: Vec::new(),
            pending_from: 0,
            ended: false,
            announced: false,
        };
        song.set_level(level);
        Ok(song)
    }

    fn set_level(&mut self, on: bool) {
        if on != self.leveler.is_some() {
            self.leveler = on.then(|| Leveler::new(self.download.loudness, self.rate));
        }
    }

    /// Çözülmüş, henüz kullanılmamış örnekler.
    fn ready(&self) -> &[f32] {
        &self.pending[self.pending_from..]
    }

    /// `ready` boşsa doldurur; şarkı bittiyse `false`.
    fn fill(&mut self) -> Result<bool, String> {
        while self.ready().is_empty() && !self.ended {
            self.decode_next()?;
        }
        Ok(!self.is_over())
    }

    /// `ready`nin başından bu kadar kare kullanıldı.
    fn advance(&mut self, frames: usize) {
        self.pending_from = (self.pending_from + frames * 2).min(self.pending.len());
        self.used += frames as u64;
    }

    fn is_over(&self) -> bool {
        self.ended && self.ready().is_empty()
    }

    /// Bitmesine kaç saniye var?
    fn left(&self) -> Option<f64> {
        let at = self.from + self.used as f64 / f64::from(self.rate.max(1));
        Some((self.length? - at).max(0.0))
    }

    /// Sıradaki paketi `pending` içine çözer.
    fn decode_next(&mut self) -> Result<(), String> {
        let packet = match self.format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => {
                self.ended = true;
                return Ok(());
            }
            Err(DecodeError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                self.ended = true;
                return Ok(());
            }
            Err(e) => return Err(e.to_string()),
        };
        if packet.track_id != self.track_id {
            return Ok(());
        }
        let decoded = match self.decoder.decode(&packet) {
            Ok(decoded) => decoded,
            Err(DecodeError::DecodeError(_)) => return Ok(()), // bozuk paketi atla
            Err(e) => return Err(e.to_string()),
        };

        self.rate = decoded.spec().rate();
        let channels = decoded.spec().channels().count();
        decoded.copy_to_vec_interleaved(&mut self.pending);
        self.pending_from = 0;
        match channels {
            2 => {}
            1 => self.pending = self.pending.iter().flat_map(|&s| [s, s]).collect(),
            n => self.pending = self.pending.chunks_exact(n).flat_map(|f| [f[0], f[1]]).collect(),
        }
        if let Some(leveler) = &mut self.leveler {
            leveler.apply(&mut self.pending);
        }
        Ok(())
    }

    /// İstenen yere en yakın pakete atlar, gerçekte varılan saniyeyi döner.
    fn seek(&mut self, secs: f64) -> Result<f64, String> {
        let time = Time::try_from_secs_f64(secs.max(0.0)).ok_or("Geçersiz konum")?;
        let to = SeekTo::Time { time, track_id: Some(self.track_id) };
        let reached = self
            .format
            .seek(SeekMode::Coarse, to)
            .map_err(|e| format!("Bu konuma atlanamadı: {e}"))?;
        self.decoder.reset();
        self.pending.clear();
        self.pending_from = 0;
        self.ended = false;
        self.used = 0;
        let reached = self.time_base.and_then(|base| base.calc_time(reached.actual_ts));
        self.from = reached.map_or(secs, |t| t.as_secs_f64());
        Ok(self.from)
    }
}

/// Şarkının tamamını çözüp yüksekliğini ölçer; `level` ise eşitlendikten sonrakini.
#[cfg(test)]
pub fn measure(download: Arc<Download>, level: bool) -> Result<f32, String> {
    let mut song = Song::open(0, download, level)?;
    let mut meter = crate::loudness::Meter::new(song.rate);
    while song.fill()? {
        meter.listen(song.ready());
        song.advance(song.ready().len() / 2);
    }
    meter.loudness().ok_or("ses yok".into())
}

/// İki şarkıyı karıştırıp `out`un sonuna ekler: biri kısılırken öteki açılır. `t` karenin
/// geçişteki yeri, 0 ile 1 arası.
///
/// Doğrusal kıssaydık ortada ses çukurlaşırdı; sinüs ve kosinüsle toplam güç sabit kalır.
fn blend(out: &mut Vec<f32>, frames: usize, old: &[f32], new: &[f32], t: impl Fn(usize) -> f32) {
    for i in 0..frames {
        let (rising, falling) = (t(i) * std::f32::consts::FRAC_PI_2).sin_cos();
        for channel in [2 * i, 2 * i + 1] {
            let old = old.get(channel).copied().unwrap_or(0.0);
            let new = new.get(channel).copied().unwrap_or(0.0);
            out.push(old * falling + new * rising);
        }
    }
}

/// Tek yazar, tek okur için kilitsiz halka tampon.
///
/// `read` ve `write` hiç geri sarılmaz, sürekli artar; gerçek yer `konum & mask`.
/// Örnekleri `AtomicU32` içinde bit olarak tutmak `unsafe` yazmaktan kurtarıyor.
struct Ring {
    slots: Box<[AtomicU32]>,
    mask: u64,
    read: AtomicU64,
    write: AtomicU64,
    /// Okur, bundan önceki örnekleri çalmadan atlar.
    skip_to: AtomicU64,
}

impl Ring {
    fn new(capacity: usize) -> Self {
        assert!(capacity.is_power_of_two());
        Self {
            slots: (0..capacity).map(|_| AtomicU32::new(0)).collect(),
            mask: capacity as u64 - 1,
            read: AtomicU64::new(0),
            write: AtomicU64::new(0),
            skip_to: AtomicU64::new(0),
        }
    }

    fn slot(&self, at: u64) -> &AtomicU32 {
        &self.slots[(at & self.mask) as usize]
    }

    fn used(&self) -> u64 {
        let read = self.read.load(Ordering::Acquire).max(self.skip_to.load(Ordering::Relaxed));
        self.write.load(Ordering::Relaxed) - read
    }

    fn is_empty(&self) -> bool {
        self.used() == 0
    }

    /// Yazar tarafı: sığdığı kadarını ekler, eklenen örnek sayısını döner.
    fn push(&self, samples: &[f32]) -> usize {
        let free = self.slots.len() - self.used() as usize;
        // Çift sayıda tut ki sol ve sağ kanal karışmasın.
        let n = samples.len().min(free) & !1;
        let write = self.write.load(Ordering::Relaxed);
        for (at, sample) in (write..).zip(&samples[..n]) {
            self.slot(at).store(sample.to_bits(), Ordering::Relaxed);
        }
        // Release: okur yeni `write` değerini görüyorsa örnekleri de görür.
        self.write.store(write + n as u64, Ordering::Release);
        n
    }

    /// Yazar tarafı: çalınmamış her şeyi geçersiz kılar.
    fn flush(&self) {
        self.skip_to.store(self.write.load(Ordering::Relaxed), Ordering::Release);
    }

    /// Birazdan çalınacak ses, tek kanal; o kadar ses yoksa `None`. Çalınmış olana değil
    /// sıradakine bakıyoruz: çalınanın yeri hemen yeni sesle doluyor.
    fn peek<const N: usize>(&self) -> Option<[f32; N]> {
        let skip_to = self.skip_to.load(Ordering::Acquire);
        let from = self.read.load(Ordering::Relaxed).max(skip_to);
        if from + 2 * N as u64 > self.write.load(Ordering::Acquire) {
            return None;
        }
        let sample = |at| f32::from_bits(self.slot(at).load(Ordering::Relaxed));
        Some(std::array::from_fn(|i| {
            let at = from + 2 * i as u64;
            (sample(at) + sample(at + 1)) / 2.0
        }))
    }

    /// Okur tarafı: `out`u stereo kareler hâlinde doldurur. `shape` false dönerse
    /// o kare tüketilmez ve sessizlik yazılır.
    fn drain(&self, out: &mut [f32], mut shape: impl FnMut(&mut [f32]) -> bool) {
        let skip_to = self.skip_to.load(Ordering::Acquire);
        let mut read = self.read.load(Ordering::Relaxed).max(skip_to);
        let write = self.write.load(Ordering::Acquire);
        for frame in out.chunks_mut(2) {
            if frame.len() == 2 && read + 2 <= write {
                frame[0] = f32::from_bits(self.slot(read).load(Ordering::Relaxed));
                frame[1] = f32::from_bits(self.slot(read + 1).load(Ordering::Relaxed));
                if shape(frame) {
                    read += 2;
                    continue;
                }
            }
            frame.fill(0.0);
        }
        self.read.store(read, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn take(ring: &Ring, n: usize) -> Vec<f32> {
        let mut out = vec![9.0; n];
        ring.drain(&mut out, |_| true);
        out
    }

    #[test]
    fn ring_wraps_and_reports_full() {
        let ring = Ring::new(4);
        assert_eq!(ring.push(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]), 4);
        assert_eq!(ring.push(&[5.0, 6.0]), 0);
        assert_eq!(take(&ring, 2), [1.0, 2.0]);
        assert_eq!(ring.push(&[5.0, 6.0]), 2);
        assert_eq!(take(&ring, 6), [3.0, 4.0, 5.0, 6.0, 0.0, 0.0]);
        assert!(ring.is_empty());
    }

    #[test]
    fn flush_drops_unplayed_samples() {
        let ring = Ring::new(8);
        ring.push(&[1.0, 2.0, 3.0, 4.0]);
        ring.flush();
        assert!(ring.is_empty());
        assert_eq!(ring.push(&[5.0; 8]), 8);
        assert_eq!(take(&ring, 2), [5.0, 5.0]);
    }

    #[test]
    fn peeking_takes_nothing() {
        let ring = Ring::new(8);
        ring.push(&[1.0, 3.0, 5.0, 7.0]);
        assert_eq!(ring.peek::<2>(), Some([2.0, 6.0]));
        assert_eq!(ring.peek::<3>(), None);
        assert_eq!(take(&ring, 4), [1.0, 3.0, 5.0, 7.0]);
        assert_eq!(ring.peek::<1>(), None);
    }

    #[test]
    fn rejected_frames_are_silent_and_kept() {
        let ring = Ring::new(4);
        ring.push(&[1.0, 2.0]);
        let mut out = [9.0; 2];
        ring.drain(&mut out, |_| false);
        assert_eq!(out, [0.0, 0.0]);
        assert_eq!(take(&ring, 2), [1.0, 2.0]);
    }

    #[test]
    fn blending_keeps_the_loudness() {
        let mut out = Vec::new();
        blend(&mut out, 5, &[1.0; 10], &[], |i| i as f32 / 4.0);
        let mut new = Vec::new();
        blend(&mut new, 5, &[], &[1.0; 10], |i| i as f32 / 4.0);
        assert_eq!((out[0], new[0]), (1.0, 0.0));
        assert!(out[9].abs() < 1e-6 && new[9] == 1.0);
        for (old, new) in out.iter().zip(&new) {
            assert!((old * old + new * new - 1.0).abs() < 1e-5);
        }
    }

    /// Gerçek iki şarkı arasında yumuşak geçiş, sessizce: ilkinin sonuna atla, geçişi izle,
    /// duyulmadan geri sar, yeniden geç, yeni şarkıda gezin.
    #[test]
    #[ignore = "internet ve ses aygıtı ister"]
    fn crossfades_between_real_songs() {
        let agent = crate::http_agent();
        let login = Arc::new(crate::login::Keeper::new(None));
        let client = crate::api::Client { agent: agent.clone(), login, high_quality: true };
        let find = |id: &str| {
            crate::resolver::resolve(id, &client, crate::resolver::Source::Anonymous).unwrap()
        };
        let (first, second) = thread::scope(|scope| {
            let first = scope.spawn(|| find("4D7u5KF7SP8"));
            (find("a5uQMwRMHcs"), first.join().unwrap())
        });
        let (first, second) = (second, first);
        let (tx, rx) = mpsc::channel();
        let mut player = Player::new(agent, move |generation, event| {
            tx.send((generation, event)).unwrap();
        });
        player.set_volume(0.0);
        let wait = Duration::from_secs(20);
        let old = player.load(first, 0.0).unwrap();
        assert!(matches!(rx.recv_timeout(wait), Ok((g, Event::Started)) if g == old));

        // Şarkı 6:10; 5 saniyelik geçiş 365. saniyede başlamalı.
        let new = player.line_up(second, 5.0).unwrap();
        let clicked = Instant::now();
        while player.downloaded() < 1.0 && clicked.elapsed() < wait {
            thread::sleep(Duration::from_millis(50));
        }
        player.seek(362.0);
        thread::sleep(Duration::from_millis(1500));
        assert!(rx.try_recv().is_err(), "geçiş duyulmadan haber verildi");
        let at = player.position();
        assert!((362.5..364.5).contains(&at), "geçişten önceki konum {at}");

        // Motor karıştırmaya çoktan başladı ama daha duyulmadı; geri sarınca eski şarkı sürmeli.
        player.seek(360.0);
        thread::sleep(Duration::from_millis(700));
        let at = player.position();
        assert!((360.0..361.5).contains(&at), "geri sarınca konum {at}");

        let started = Instant::now();
        let event = rx.recv_timeout(wait).unwrap();
        assert!(matches!(event, (g, Event::Crossed(n)) if g == old && n == new), "{event:?}");
        println!("geri sardıktan {:.1} sn sonra geçti", started.elapsed().as_secs_f32() + 0.7);
        assert!((3.0..6.5).contains(&started.elapsed().as_secs_f32()));
        player.crossed();
        assert!(player.position() < 0.3, "yeni şarkının konumu {}", player.position());
        thread::sleep(Duration::from_secs(2));
        let at = player.position();
        assert!((1.7..2.4).contains(&at), "2 sn sonra konum {at}");

        // Geçiş sürerken yeni şarkıda gezinmek.
        player.seek(60.0);
        thread::sleep(Duration::from_secs(1));
        let at = player.position();
        assert!((60.3..61.5).contains(&at), "gezinince konum {at}");
        assert!(rx.try_recv().is_err());
    }

    /// Çalarken hız, ton ve ses eşitleme değişsin: saat şaşmamalı, geçiş zamanında olmalı.
    #[test]
    #[ignore = "internet ve ses aygıtı ister"]
    fn shape_changes_while_playing() {
        let agent = crate::http_agent();
        let login = Arc::new(crate::login::Keeper::new(None));
        let client = crate::api::Client { agent: agent.clone(), login, high_quality: true };
        let find = |id: &str| {
            crate::resolver::resolve(id, &client, crate::resolver::Source::Anonymous).unwrap()
        };
        let (first, second) = thread::scope(|scope| {
            let second = scope.spawn(|| find("4D7u5KF7SP8"));
            (find("a5uQMwRMHcs"), second.join().unwrap())
        });
        assert_eq!(first.loudness, None);
        let (tx, rx) = mpsc::channel();
        let mut player = Player::new(agent, move |generation, event| {
            tx.send((generation, event)).unwrap();
        });
        player.set_volume(0.0);
        let length = f64::from(first.seconds.unwrap());
        let old = player.load(first, 0.0).unwrap();
        let wait = Duration::from_secs(20);
        assert!(matches!(rx.recv_timeout(wait), Ok((g, Event::Started)) if g == old));
        thread::sleep(Duration::from_millis(1500));

        for (tempo, level) in [
            (Tempo { speed: 1.5, pitch: 1.0 }, false),
            (Tempo { speed: 0.8, pitch: 0.8 }, true),
            (Tempo::NORMAL, true),
            (Tempo { speed: 2.0, pitch: 1.3 }, true),
        ] {
            let before = player.position();
            player.set_shape(tempo, level);
            thread::sleep(Duration::from_millis(300));
            let from = player.position();
            assert!((-0.05..0.9).contains(&(from - before)), "{tempo:?}: {before} → {from}");
            thread::sleep(Duration::from_millis(1500));
            let passed = player.position() - from;
            let expected = 1.5 * f64::from(tempo.speed);
            println!("{tempo:?}: 1,5 saniyede {passed:.2} sn ilerledi");
            assert!((passed - expected).abs() < 0.12, "{tempo:?}: {passed}, beklenen {expected}");
            assert!(player.sound().is_some());
        }

        // İki kat hızda, son 4 duyulan saniyede (şarkının 8 saniyesi) geçilmeli.
        let new = player.line_up(second, 4.0).unwrap();
        let clicked = Instant::now();
        while player.downloaded() < 1.0 && clicked.elapsed() < wait {
            thread::sleep(Duration::from_millis(50));
        }
        player.seek(length - 14.0);
        let started = Instant::now();
        let event = rx.recv_timeout(wait).unwrap();
        assert!(matches!(event, (g, Event::Crossed(n)) if g == old && n == new), "{event:?}");
        let took = started.elapsed().as_secs_f32();
        println!("atladıktan {took:.2} sn sonra geçti");
        assert!((2.6..3.6).contains(&took));
        player.crossed();
        thread::sleep(Duration::from_secs(1));
        let at = player.position();
        assert!((1.7..2.4).contains(&at), "yeni şarkının konumu {at}");
        player.set_paused(true);
        assert!(player.sound().is_none());
    }

    /// Tıklamadan sesin ses kartına ulaşmasına kadar geçen süre, sessizce.
    #[test]
    #[ignore = "Premium girişi ve ses aygıtı ister"]
    fn prepared_songs_start_at_once() {
        use crate::resolver::{Source, resolve};
        let agent = crate::http_agent();
        let login = Arc::new(crate::login::Keeper::new(crate::session::Session::load()));
        let client = crate::api::Client { agent: agent.clone(), login, high_quality: true };
        crate::solver::prepare(&agent);
        let (tx, rx) = mpsc::channel();
        let mut player = Player::new(agent, move |_, event| tx.send(event).unwrap());
        player.set_volume(0.0);
        for (id, prepared) in
            [("qe8Q7mjxjig", true), ("4D7u5KF7SP8", true), ("a5uQMwRMHcs", false)]
        {
            let find = || resolve(id, &client, Source::Direct).unwrap();
            let mut info = find();
            assert_eq!(info.source, Source::Direct);
            if prepared {
                player.prepare(&info);
                thread::sleep(Duration::from_secs(1));
            }
            let clicked = Instant::now();
            if !prepared {
                info = find();
            }
            player.load(info, 0.0).unwrap();
            let first = rx.recv_timeout(Duration::from_secs(10)).unwrap();
            assert!(matches!(first, Event::Started), "{first:?}");
            while player.position() == 0.0 && clicked.elapsed().as_secs() < 5 {
                thread::sleep(Duration::from_millis(1));
            }
            let took = clicked.elapsed();
            println!("{id}: hazır={prepared}, tıklamadan sese {} ms", took.as_millis());
            assert!(took < Duration::from_millis(if prepared { 250 } else { 1500 }), "{took:?}");
            thread::sleep(Duration::from_millis(700));
        }
    }

    /// Çalarken çıkış aygıtı değişince şarkı kaldığı yerden sürmeli; olmayan aygıtta Windows'un
    /// seçtiğine düşmeli.
    #[test]
    #[ignore = "internet ve ses aygıtı ister"]
    fn speaker_changes_while_playing() {
        let all = speakers();
        println!("{} çıkış: {:?}", all.len(), all.iter().map(|s| &s.name).collect::<Vec<_>>());
        assert!(!all.is_empty());
        let login = Arc::new(crate::login::Keeper::new(None));
        let client = crate::api::Client { agent: crate::http_agent(), login, high_quality: true };
        let source = crate::resolver::Source::Anonymous;
        let info = crate::resolver::resolve("4D7u5KF7SP8", &client, source).unwrap();
        let (tx, rx) = mpsc::channel();
        let mut player = Player::new(crate::http_agent(), move |generation, event| {
            tx.send((generation, event)).unwrap();
        });
        player.set_volume(0.0);
        player.load(info, 0.0).unwrap();
        let first = rx.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(matches!(first, (_, Event::Started)), "{first:?}");
        let missing = Speaker { id: "wasapi:{0.0.0.00000000}.{yok}".into(), name: "Yok".into() };
        let turns = all.iter().map(|s| (Some(s), false)).chain([(Some(&missing), true), (None, false)]);
        for (speaker, astray) in turns {
            thread::sleep(Duration::from_millis(700));
            let before = player.position();
            player.set_speaker(speaker.map(|s| s.id.clone()));
            thread::sleep(Duration::from_millis(1500));
            let moved = player.position() - before;
            println!("{}: 1,5 sn'de {moved:.2} sn", speaker.map_or("varsayılan", |s| &s.name));
            assert!((0.9..1.8).contains(&moved), "ses kesildi ya da atladı");
            assert_eq!(player.astray(), astray);
        }
        assert!(rx.try_recv().is_err(), "beklenmeyen olay");
    }

    /// Gerçek bir şarkıyı uçtan uca, sessizce çalar. İnternet, yt-dlp ve ses aygıtı ister:
    /// `cargo test -- --ignored`
    #[test]
    #[ignore = "internet ve ses aygıtı ister"]
    fn plays_a_real_song() {
        let agent = crate::http_agent();
        let login = Arc::new(crate::login::Keeper::new(None));
        let client = crate::api::Client { agent, login, high_quality: true };
        let source = crate::resolver::Source::Anonymous;
        let info = crate::resolver::resolve("4D7u5KF7SP8", &client, source).unwrap();
        let (tx, rx) = mpsc::channel();
        let mut player = Player::new(crate::http_agent(), move |generation, event| {
            tx.send((generation, event)).unwrap();
        });
        player.set_volume(0.0);
        let wait = Duration::from_secs(20);

        let started = Instant::now();
        let generation = player.load(info.clone(), 0.0).unwrap();
        let first = rx.recv_timeout(wait).unwrap();
        println!("adresten sese {:.2} sn", started.elapsed().as_secs_f32());
        assert!(matches!(first, (g, Event::Started) if g == generation), "{first:?}");
        thread::sleep(Duration::from_secs(2));
        let at = player.position();
        assert!((1.2..2.5).contains(&at), "2 sn sonra konum {at}");

        // Kaldığı yerden: baştan bir şey duyulmadan, 90. saniyeden başlamalı.
        let started = Instant::now();
        let generation = player.load(info, 90.0).unwrap();
        assert_eq!(player.position(), 90.0);
        let first = rx.recv_timeout(wait).unwrap();
        println!("90. saniyeden sese {:.2} sn", started.elapsed().as_secs_f32());
        assert!(matches!(first, (g, Event::Started) if g == generation), "{first:?}");
        thread::sleep(Duration::from_secs(1));
        let at = player.position();
        assert!((90.4..91.3).contains(&at), "devam edince konum {at}");

        player.set_paused(true);
        thread::sleep(Duration::from_millis(500));
        let paused_at = player.position();
        thread::sleep(Duration::from_millis(500));
        assert_eq!(player.position(), paused_at);
        player.set_paused(false);

        // Şarkı 6:10; sona yakın atlayınca bitmeli.
        player.seek(366.0);
        assert_eq!(player.position(), 366.0);
        let last = rx.recv_timeout(wait).unwrap();
        assert!(matches!(last, (_, Event::Finished)), "{last:?}");
        assert!(player.position() > 368.0, "bitiş konumu {}", player.position());
    }
}
