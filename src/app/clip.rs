//! Çalan şarkının klibi: bulunması, açılması, sese uydurulması.
//!
//! Ses her zaman bizim oynatıcıdan çalıyor, klip sessiz ve ona uyuyor. Klip şarkının kendisi
//! değil de ayrı bir videoysa (girişi, arası farklı olabiliyor) ses de o videodan çalınıyor.

use std::time::{Duration, Instant};

use egui::Rect;

use super::{App, Lazy, Msg, Phase};
use crate::shell::NativeWindow;
use crate::video::{self, NO_VIDEO, ResolvedVideo, Scene, Status, VideoPlayer};

/// Görünmeyen klip bu kadar sonra kapatılır; bellekte onlarca MB tutuyor. Dönünce yeniden açılır.
const REST: Duration = Duration::from_secs(20);

#[derive(Default)]
pub struct Clip {
    /// Kapağın yerinde klip mi var?
    pub(crate) on: bool,
    /// Klip sayfanın tamamını kaplıyor.
    pub(crate) theater: bool,
    pub(crate) found: Lazy<ResolvedVideo>,
    /// Çalan şarkının klibi arandı ve bulunamadı.
    pub(crate) missing: bool,
    pub(crate) player: VideoPlayer,
    /// Bu karede klibe ayrılan yer.
    pub(crate) place: Option<Rect>,
    /// Ses şarkının değil bu videonun sesi.
    pub(super) id: Option<String>,
    pub(super) seconds: Option<u32>,
    /// Klip bunun içinde açılıyor.
    pub(crate) window: Option<NativeWindow>,
    /// Ne zamandır görünmüyor?
    unseen: Option<Instant>,
}

impl Clip {
    fn close(&mut self) {
        self.player.stop();
        (self.found, self.id, self.seconds) = (Lazy::NotAsked, None, None);
    }

    /// Başka şarkıya geçildi.
    pub(super) fn forget(&mut self) {
        self.close();
        (self.missing, self.place) = (false, None);
    }

    /// Bulunamadıysa nedenini not eder. Klip gerçekten yoksa `true`: kapağa dönülür, düğme
    /// kapanır. Bağlantı hatası böyle sayılmaz, yeniden denenebilir.
    fn fail(&mut self, why: String) -> bool {
        if why != NO_VIDEO {
            self.found = Lazy::Missing(why);
            return false;
        }
        self.close();
        (self.missing, self.on, self.theater) = (true, false, false);
        true
    }
}

impl App {
    pub(super) fn find_clip(&mut self) {
        if !self.clip.on || !self.player_page || !matches!(self.clip.found, Lazy::NotAsked) {
            return;
        }
        let Some(track) = self.current_track().cloned() else { return };
        let client = self.client.clone();
        self.clip.found = Lazy::Loading;
        self.outbox.run(move || {
            let found = video::resolve(&client, &track);
            Msg::Video(track.id, found)
        });
    }

    pub(super) fn retry_clip(&mut self) {
        self.clip.player.stop();
        self.clip.found = Lazy::NotAsked;
        self.find_clip();
    }

    pub(super) fn show_clip(&mut self, on: bool) {
        if self.clip.on == on || on && self.clip.missing {
            return;
        }
        self.clip.on = on;
        if on {
            return self.find_clip();
        }
        let was_heard = self.clip.id.is_some();
        self.clip.close();
        self.clip.theater = false;
        if was_heard {
            self.back_to_song();
        }
    }

    /// Ses klibinkiydi; şarkının kendisine aynı yerden dönülür.
    fn back_to_song(&mut self) {
        let start = self.same_place(self.current_track().and_then(|track| track.seconds));
        self.change_sound(start);
    }

    pub(super) fn receive_clip(&mut self, outcome: Result<ResolvedVideo, String>) {
        let found = match outcome {
            Ok(found) => found,
            Err(why) => {
                let was_heard = self.clip.id.is_some();
                if self.clip.fail(why) {
                    self.say(NO_VIDEO);
                    if was_heard {
                        self.back_to_song();
                    }
                }
                return;
            }
        };
        let start = self.same_place(found.seconds);
        let other_sound = found.switched && self.clip.id.as_ref() != Some(&found.video_id);
        if other_sound {
            (self.clip.id, self.clip.seconds) = (Some(found.video_id.clone()), found.seconds);
        }
        self.clip.found = Lazy::Ready(found);
        self.open_clip(start);
        if other_sound && matches!(self.phase, Phase::Playing | Phase::Paused | Phase::Loading) {
            self.change_sound(start);
        }
    }

    fn open_clip(&mut self, start: f64) {
        if let (Lazy::Ready(found), Some(window)) = (&self.clip.found, self.clip.window) {
            self.clip.player.load(window, &self.client.agent, found, start);
        }
    }

    /// Şarkının şu anki yeri; `length` saniyelik öbür kayıtta o an yoksa baştan.
    fn same_place(&self, length: Option<u32>) -> f64 {
        let now = self.position();
        if length.is_some_and(|length| now >= f64::from(length) - 2.0) { 0.0 } else { now }
    }

    fn change_sound(&mut self, start: f64) {
        (self.resume_at, self.continues) = (Some(start), true);
        self.phase = Phase::Loading;
        self.load_current();
    }

    /// Klibi yerine koyar ve sese uydurur. `holes`: üstünde duran menüler, ipuçları.
    pub(crate) fn sync_clip(&mut self, shown: bool, holes: Vec<Rect>, scale: f32) {
        let place = self.clip.place.filter(|_| shown && matches!(self.clip.found, Lazy::Ready(_)));
        if place.is_none() {
            return self.hide_clip();
        }
        self.clip.unseen = None;
        let audio = match self.scrub {
            Some(at) => f64::from(at) * self.active_seconds().map_or(0.0, f64::from),
            None => self.position(),
        };
        if self.clip.player.status() == Status::Empty {
            self.open_clip(audio);
        }
        self.clip.player.sync(&Scene {
            place,
            holes,
            scale,
            playing: self.phase == Phase::Playing && self.scrub.is_none(),
            audio,
            speed: f64::from(self.settings.speed),
        });
    }

    pub(super) fn hide_clip(&mut self) {
        if self.clip.player.status() == Status::Empty {
            return;
        }
        self.clip.player.sync(&Scene::default());
        let since = *self.clip.unseen.get_or_insert_with(Instant::now);
        match REST.checked_sub(since.elapsed()) {
            Some(left) => self.outbox.ctx.request_repaint_after(left + Duration::from_millis(50)),
            None => {
                self.clip.player.stop();
                self.clip.unseen = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_missing_clip_locks_the_button() {
        let mut clip = Clip { on: true, theater: true, ..Clip::default() };
        assert!(!clip.fail("bağlantı koptu".into()));
        assert!(clip.on && !clip.missing && matches!(clip.found, Lazy::Missing(_)));

        assert!(clip.fail(NO_VIDEO.into()));
        assert!(!clip.on && !clip.theater && clip.missing);

        clip.forget();
        assert!(!clip.missing, "yeni şarkıya da yok dendi");
    }
}
