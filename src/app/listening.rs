//! Dinlemenin çevresindeki işler: kaldığın yer, istatistikler ve uyku zamanlayıcı.

use std::time::{Duration, Instant};

use super::{App, Body, Msg, Page, Phase, Section};
use crate::api::Track;
use crate::memory::Place;
use crate::mixes;
use crate::stats::{self, Period, Play, Report};

/// Bu kadar saniye çalmadan geçilen şarkı YouTube geçmişinde dinlenmiş sayılmaz.
pub(super) const LISTENED: f64 = 10.0;

/// Çalan şarkının ne kadar dinlendiği.
pub(super) struct Listening {
    pub(super) track: Track,
    seconds: f64,
    /// Son bakılan an ve şarkının o andaki saniyesi; çalmıyorken yok.
    last: Option<(Instant, f64)>,
}

impl Listening {
    fn new(track: Track, seconds: f64) -> Self {
        Self { track, seconds, last: None }
    }

    fn play(&self) -> Option<Play> {
        stats::counts(self.seconds, self.track.seconds).then(|| Play {
            at: stats::now(),
            seconds: self.seconds.round() as u32,
            track: self.track.clone(),
        })
    }
}

/// Müziğin kendiliğinden duracağı an.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sleep {
    /// Seçilen dakika ve onun dolacağı an.
    At(u64, Instant),
    /// Çalan şarkı bitince.
    SongEnd,
}

impl Sleep {
    pub fn after(minutes: u64) -> Self {
        Self::At(minutes, Instant::now() + Duration::from_secs(minutes * 60))
    }
}

/// Uyku zamanlayıcının seçenekleri, dakika.
pub const SLEEP_MINUTES: [u64; 5] = [15, 30, 45, 60, 90];

/// İstatistik sayfası.
pub struct StatsPage {
    plays: Vec<Play>,
    pub period: Period,
    /// Seçilebilen dönemler ve adları.
    pub periods: Vec<(Period, String)>,
    /// `None`: dosya okunuyor.
    pub report: Option<Report>,
}

impl App {
    // --- Kaldığın yer -----------------------------------------------------------------

    /// Çalan şarkının bulunduğu saniye. Şarkı yüklenmemişse kaldığı, yani devam edeceği yer.
    pub(crate) fn position(&self) -> f64 {
        match self.phase {
            Phase::Playing | Phase::Paused => self.player.position(),
            _ => self.resume_at.unwrap_or(0.0),
        }
    }

    /// Geçen seferki sırayı ve şarkıyı, kaldığı yerde bekler hâlde geri getirir.
    pub(super) fn restore(&mut self, queue: Vec<Track>, place: Place) {
        let Some(track) = queue.get(place.current).cloned() else { return };
        self.queue = queue;
        self.point_at(place.current);
        self.resume_at = Some(place.second);
        // Buraya kadar dinlendiyse geçmişe o zaman işlenmişti.
        self.noted = if place.second > LISTENED { self.loaded } else { u64::MAX };
        self.listening = Some(Listening::new(track, place.listened));
    }

    /// Kalınan yeri ve değişen ayarları diske yazar. Her karede çağrılır; işini birkaç saniyede bir yapar.
    pub(super) fn remember(&mut self, now: bool) {
        const EVERY: Duration = Duration::from_secs(5);
        let playing = self.phase == Phase::Playing;
        if !now && !self.changed && !playing {
            return;
        }
        let passed = self.remembered_at.elapsed();
        if !now && passed < EVERY {
            // Pencere görünmüyorken başka uyandıran yok.
            return self.outbox.ctx.request_repaint_after(EVERY - passed);
        }
        self.changed = false;
        self.remembered_at = Instant::now();
        if self.settings != self.saved {
            self.settings.save();
            self.saved = self.settings.clone();
        }
        let place = Place {
            current: self.current.unwrap_or(0),
            id: self.current_track().map(|track| track.id.clone()).unwrap_or_default(),
            second: (self.position() * 10.0).round() / 10.0,
            listened: self.listening.as_ref().map_or(0.0, |listening| listening.seconds.round()),
            window: self.window,
        };
        // Sırada şarkı olup hiçbiri seçili değilse hatırlanacak bir yer de yok.
        let queue = if self.current.is_some() { &self.queue[..] } else { &[] };
        self.memory.save(queue, place);
    }

    // --- İstatistikler ----------------------------------------------------------------

    /// Yeni bir şarkı çalmaya başlıyor.
    pub(super) fn start_listening(&mut self) {
        self.close_listening();
        self.listening = self.current_track().map(|track| Listening::new(track.clone(), 0.0));
    }

    /// Dinlenen süreyi sayar. Her karede çağrılır.
    pub(super) fn count_listening(&mut self) {
        let now = (self.phase == Phase::Playing).then(|| (Instant::now(), self.player.position()));
        let speed = f64::from(self.settings.speed);
        let Some(listening) = &mut self.listening else { return };
        if let (Some((then, from)), Some((now, to))) = (listening.last, now) {
            // İkisinin küçüğü: başka yere atlayınca saniye, bilgisayar uyuyup uyanınca saat sıçrar.
            let moved = (to - from).abs() / speed;
            listening.seconds += (now - then).as_secs_f64().min(moved);
        }
        listening.last = now;
    }

    /// Şarkıdan ayrılıyoruz; yeterince dinlendiyse istatistiklere yazar.
    pub(super) fn close_listening(&mut self) {
        self.count_listening();
        let play = self.listening.take().and_then(|listening| listening.play());
        if let Some(play) = play.filter(|_| self.settings.stats) {
            let _ = stats::add(&play); // yazılamazsa bir şarkı eksik sayılır, o kadar
            self.refresh_mixes();
        }
    }

    pub(crate) fn refresh_mixes(&self) {
        self.outbox.run(|| Msg::Mixes(mixes::shelf(&stats::load(), stats::now())));
    }

    pub(super) fn open_stats(&mut self) {
        let number = self.new_number();
        let page = StatsPage { plays: Vec::new(), period: Period::Days(7), periods: Vec::new(), report: None };
        self.push(number, Body::Stats(page));
        self.load_stats(number);
    }

    pub(super) fn load_stats(&self, number: u64) {
        // Şu an çalan da sayılsın; dosyaya ancak bitince yazılıyor.
        let now = self.listening.as_ref().and_then(Listening::play).filter(|_| self.settings.stats);
        self.outbox.run(move || Msg::Stats(number, stats::load().into_iter().chain(now).collect()));
    }

    pub(super) fn receive_stats(&mut self, number: u64, plays: Vec<Play>) {
        let page = self.pages.iter_mut().find(|page| page.number == number);
        let Some(Page { loading, body: Body::Stats(page), .. }) = page else { return };
        *loading = false;
        let now = stats::now();
        let years = stats::years(&plays, now).into_iter();
        let named = [(Period::Days(7), "Son 7 gün".into()), (Period::Days(30), "Son 30 gün".into())];
        page.periods = named
            .into_iter()
            .chain(years.map(|year| (Period::Year(year), year.to_string())))
            .chain([(Period::All, "Tümü".into())])
            .collect();
        page.report = Some(stats::report(&plays, page.period, now));
        page.plays = plays;
    }

    pub(super) fn choose_period(&mut self, period: Period) {
        if let Some(Page { body: Body::Stats(page), .. }) = self.pages.last_mut() {
            page.period = period;
            page.report = Some(stats::report(&page.plays, period, stats::now()));
        }
    }

    pub(super) fn clear_stats(&mut self) {
        self.dialog = None;
        if let Some(listening) = &mut self.listening {
            listening.seconds = 0.0;
        }
        match stats::clear() {
            Ok(()) => self.say("İstatistikler silindi"),
            Err(e) => self.say(&format!("İstatistikler silinemedi: {e}")),
        }
        self.refresh_mixes();
        if self.section() == Some(Section::Stats) {
            self.reload();
        }
    }

    // --- Uyku zamanlayıcı -------------------------------------------------------------

    pub(super) fn set_sleep(&mut self, sleep: Option<Sleep>) {
        self.sleep = sleep;
        self.player.set_dim(1.0);
        match sleep {
            Some(Sleep::At(minutes, _)) => {
                self.say(&format!("Müzik {minutes} dakika sonra duracak"));
            }
            Some(Sleep::SongEnd) => self.say("Bu şarkı bitince müzik duracak"),
            None => self.say("Uyku zamanlayıcı kapatıldı"),
        }
    }

    /// Uykuya kaç saniye kaldı?
    pub(crate) fn sleep_left(&self) -> Option<f64> {
        match self.sleep? {
            Sleep::At(_, at) => Some(at.saturating_duration_since(Instant::now()).as_secs_f64()),
            Sleep::SongEnd => {
                let length = f64::from(self.current_track()?.seconds?);
                Some((length - self.position()).max(0.0) / f64::from(self.settings.speed))
            }
        }
    }

    /// Vakti gelince müziği usulca kısıp durdurur. Her karede çağrılır.
    pub(super) fn fall_asleep(&mut self) {
        /// Ses son bu kadar saniyede kısılır.
        const FADE: f64 = 10.0;
        let Some(Sleep::At(_, at)) = self.sleep else { return };
        let left = at.saturating_duration_since(Instant::now()).as_secs_f64();
        if left > FADE {
            // Pencere görünmüyorken başka uyandıran yok.
            return self.outbox.ctx.request_repaint_after(Duration::from_secs_f64(left - FADE + 0.01));
        }
        if left > 0.0 {
            self.player.set_dim((left / FADE) as f32);
            return self.outbox.ctx.request_repaint_after(Duration::from_millis(50));
        }
        match self.phase {
            Phase::Playing => self.toggle(),
            Phase::Loading => {
                self.player.stop();
                self.phase = Phase::Idle;
            }
            _ => {}
        }
        self.rest();
    }

    /// Şarkı bitti ve zamanlayıcı bunu bekliyordu: sıradakini gösterip dur.
    pub(super) fn sleep_after_song(&mut self) {
        self.close_listening();
        self.phase = Phase::Idle;
        if let Some(next) = self.next_index() {
            self.point_at(next);
        }
        self.rest();
    }

    fn rest(&mut self) {
        self.sleep = None;
        self.player.set_dim(1.0);
        self.say("Uyku zamanlayıcı müziği durdurdu");
    }
}
