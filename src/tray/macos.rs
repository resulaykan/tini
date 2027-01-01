//! Menü çubuğundaki simge (`macos/bridge.m` çiziyor) ve uygulamanın tek kopya çalışması.

use std::ffi::{CString, c_char, c_void};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::{Press, Song};
use crate::api::Track;
use crate::app::Phase;
use crate::session;

type TrayCb = extern "C" fn(u32, *mut c_void);

unsafe extern "C" {
    fn tini_macos_tray_init(shown: i32, rgba: *const u8, size: u32, cb: TrayCb, user_data: *mut c_void);
    fn tini_macos_tray_set_shown(shown: i32);
    fn tini_macos_tray_update(label: *const c_char, is_playing: i32, has_song: i32, has_next: i32);
    fn tini_macos_tray_shutdown();
}

extern "C" fn trampoline(action: u32, user_data: *mut c_void) {
    if user_data.is_null() {
        return;
    }
    let press = match action {
        0 => Press::Open,
        1 => Press::Toggle,
        2 => Press::Next,
        3 => Press::Previous,
        4 => Press::Quit,
        _ => return,
    };
    let cb = unsafe { &*(user_data as *const Arc<dyn Fn(Press) + Send + Sync + 'static>) };
    cb(press);
}

fn socket_path() -> PathBuf {
    session::data_dir().join("tini.sock")
}

fn send_cmd(cmd: &[u8]) -> bool {
    let path = socket_path();
    let Ok(mut stream) = UnixStream::connect(&path) else { return false };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    stream.write_all(cmd).is_ok()
}

pub fn is_running() -> bool {
    send_cmd(b"PING")
}

pub fn wake_running() -> bool {
    send_cmd(b"WAKE")
}

pub struct Tray {
    stop: Arc<AtomicBool>,
    last: Mutex<(Option<Song>, Phase, bool)>,
    thread: Option<JoinHandle<()>>,
    cb_ptr: *mut Arc<dyn Fn(Press) + Send + Sync + 'static>,
}

impl Tray {
    pub fn start(
        shown: bool,
        _agent: ureq::Agent,
        on_press: impl Fn(Press) + Send + 'static,
    ) -> Result<Self, String> {
        let locked_cb = Mutex::new(on_press);
        let shared_cb: Arc<dyn Fn(Press) + Send + Sync + 'static> = Arc::new(move |press| {
            if let Ok(cb) = locked_cb.lock() {
                cb(press);
            }
        });
        let cb_ptr = Box::into_raw(Box::new(shared_cb.clone()));

        let icon_size = 36u32;
        let pixels = crate::mark::icon_pixels(icon_size);
        unsafe {
            tini_macos_tray_init(
                i32::from(shown),
                pixels.as_ptr(),
                icon_size,
                trampoline,
                cb_ptr.cast(),
            );
        }

        let sock = socket_path();
        let _ = fs::create_dir_all(session::data_dir());
        let _ = fs::remove_file(&sock);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        let listener = UnixListener::bind(&sock).ok();
        let thread = listener.map(|listener| {
            let _ = listener.set_nonblocking(true);
            thread::spawn(move || {
                while !stop_bg.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
                            let mut buf = [0u8; 16];
                            if stream.read(&mut buf).is_ok_and(|n| &buf[..n] == b"WAKE") {
                                shared_cb(Press::Open);
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(120));
                        }
                        Err(_) => break,
                    }
                }
                let _ = fs::remove_file(&sock);
            })
        });

        Ok(Self {
            stop,
            last: Mutex::new((None, Phase::Idle, false)),
            thread,
            cb_ptr,
        })
    }

    pub fn set_shown(&self, shown: bool) {
        unsafe { tini_macos_tray_set_shown(i32::from(shown)) };
    }

    pub fn follow(&self, track: Option<&Track>, phase: &Phase, has_next: bool, _glow: bool) {
        let song = track.map(|t| Song {
            title: t.title.clone(),
            artist: t.artist.clone(),
            thumb: t.thumb.clone(),
        });
        let mut last = self.last.lock().unwrap();
        if last.0 == song && last.1 == *phase && last.2 == has_next {
            return;
        }
        *last = (song.clone(), phase.clone(), has_next);
        drop(last);

        let label = song
            .as_ref()
            .map_or_else(|| "Tını".into(), |s| shorten(&format!("{} – {}", s.title, s.artist), 80));
        let c_label = CString::new(label.replace('\0', "")).unwrap_or_default();
        let is_playing = i32::from(matches!(phase, Phase::Playing));
        let has_song = i32::from(song.is_some());
        unsafe { tini_macos_tray_update(c_label.as_ptr(), is_playing, has_song, i32::from(has_next)) };
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        unsafe { tini_macos_tray_shutdown() };
        let _ = self.cb_ptr;
    }
}

pub(super) fn shorten(text: &str, longest: usize) -> String {
    if text.chars().count() <= longest {
        return text.to_owned();
    }
    text.chars().take(longest.saturating_sub(1)).chain(['…']).collect()
}
