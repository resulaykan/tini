//! Medya tuşları ve Denetim Merkezi'ndeki şarkı bilgisi; asıl iş `macos/bridge.m` içinde.

use std::ffi::{CString, c_char, c_void};

use super::Button;
use crate::api::Track;
use crate::shell::NativeWindow;

type MediaCb = extern "C" fn(u32, *mut c_void);

unsafe extern "C" {
    fn tini_macos_media_init(cb: MediaCb, user_data: *mut c_void);
    fn tini_macos_media_show(title: *const c_char, artist: *const c_char, album: *const c_char);
    fn tini_macos_media_set_playing(playing: i32);
    fn tini_macos_media_shutdown();
}

extern "C" fn trampoline(code: u32, user_data: *mut c_void) {
    if user_data.is_null() {
        return;
    }
    let button = match code {
        0 => Button::Play,
        1 => Button::Pause,
        2 => Button::Next,
        3 => Button::Previous,
        _ => return,
    };
    let cb = unsafe { &*(user_data as *const Box<dyn Fn(Button) + Send + 'static>) };
    cb(button);
}

pub struct MediaKeys {
    callback_ptr: *mut Box<dyn Fn(Button) + Send + 'static>,
}

impl MediaKeys {
    pub fn new(_window: NativeWindow, on_press: impl Fn(Button) + Send + 'static) -> Result<Self, String> {
        let boxed: Box<Box<dyn Fn(Button) + Send + 'static>> = Box::new(Box::new(on_press));
        let ptr = Box::into_raw(boxed);
        unsafe { tini_macos_media_init(trampoline, ptr.cast()) };
        Ok(Self { callback_ptr: ptr })
    }

    pub fn show(&self, track: &Track) -> Result<(), String> {
        let title = CString::new(track.title.replace('\0', "")).unwrap_or_default();
        let artist = CString::new(track.artist.replace('\0', "")).unwrap_or_default();
        let album = CString::new(track.album.as_deref().unwrap_or_default().replace('\0', "")).unwrap_or_default();
        unsafe { tini_macos_media_show(title.as_ptr(), artist.as_ptr(), album.as_ptr()) };
        Ok(())
    }

    pub fn set_playing(&self, playing: Option<bool>) -> Result<(), String> {
        let state = match playing {
            Some(true) => 1,
            Some(false) => 0,
            None => -1,
        };
        unsafe { tini_macos_media_set_playing(state) };
        Ok(())
    }
}

impl Drop for MediaKeys {
    fn drop(&mut self) {
        unsafe { tini_macos_media_shutdown() };
        // Main queue'daki async blok tamamlanana kadar sızma riski yerine güvenli bırakma:
        // MediaKeys yalnızca uygulama kapanırken düşer.
        let _ = self.callback_ptr;
    }
}
