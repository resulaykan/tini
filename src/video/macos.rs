//! Klibi macOS'un `AVPlayer`ı sessizce çözüp kapağın yerine koyuyor (`macos/bridge.m`).

use std::ffi::{CString, c_char, c_void};

use egui::Rect;

use super::{ResolvedVideo, Scene, Status};

unsafe extern "C" {
    fn tini_macos_video_load(url: *const c_char, user_agent: *const c_char, start_secs: f64);
    fn tini_macos_video_sync(
        visible: i32,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        cx: f64,
        cy: f64,
        cw: f64,
        ch: f64,
        playing: i32,
        audio_secs: f64,
        speed: f64,
    );
    fn tini_macos_video_seek(secs: f64);
    fn tini_macos_video_status() -> i32;
    fn tini_macos_video_stop();
}

/// Yalnızca arayüz thread'inden çağrılır.
#[derive(Default)]
pub struct VideoPlayer {
    url: Option<String>,
}

impl VideoPlayer {
    /// Pencereyi köprü kendisi buluyor, parçaları da `AVPlayer` indiriyor.
    pub fn load(&mut self, _window: *mut c_void, _agent: &ureq::Agent, video: &ResolvedVideo, start: f64) {
        if self.url.as_deref() == Some(&video.url) {
            return;
        }
        let Ok(url) = CString::new(video.url.as_str()) else { return };
        let Ok(user_agent) = CString::new(video.user_agent.as_str()) else { return };
        self.url = Some(video.url.clone());
        // SAFETY: iki yazı da çağrı boyunca yaşıyor; köprü onları kopyalıyor.
        unsafe { tini_macos_video_load(url.as_ptr(), user_agent.as_ptr(), start.max(0.0)) };
    }

    pub fn sync(&self, scene: &Scene) {
        let edges = |rect: Option<Rect>| {
            let rect = rect.unwrap_or(Rect::ZERO);
            [rect.left(), rect.top(), rect.width(), rect.height()].map(f64::from)
        };
        let place = scene.place.filter(|place| place.width() > 2.0 && place.height() > 2.0);
        let [x, y, w, h] = edges(place);
        // Köprü tek delik biliyor; birden çoksa hepsini saran açılıyor.
        let holes = scene.holes.iter().filter(|hole| place.is_some_and(|place| place.intersects(**hole)));
        let [cx, cy, cw, ch] = edges(holes.copied().reduce(Rect::union));
        let (shown, playing) = (i32::from(place.is_some()), i32::from(scene.playing));
        let (audio, speed) = (scene.audio.max(0.0), scene.speed.clamp(0.25, 3.0));
        // SAFETY: yalnızca sayılar gidiyor.
        unsafe { tini_macos_video_sync(shown, x, y, w, h, cx, cy, cw, ch, playing, audio, speed) };
    }

    /// Şarkıda başka yere gidildi.
    pub fn seek(&self, to: f64) {
        if self.url.is_some() {
            // SAFETY: yalnızca sayı gidiyor.
            unsafe { tini_macos_video_seek(to.max(0.0)) };
        }
    }

    pub fn status(&self) -> Status {
        if self.url.is_none() {
            return Status::Empty;
        }
        // SAFETY: yalnızca durumu okuyor.
        match unsafe { tini_macos_video_status() } {
            1 => Status::Loading,
            2 => Status::Ready,
            3 => Status::Failed,
            _ => Status::Empty,
        }
    }

    pub fn stop(&mut self) {
        if self.url.take().is_some() {
            // SAFETY: oynatıcı boşsa bir şey yapmıyor.
            unsafe { tini_macos_video_stop() };
        }
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}
