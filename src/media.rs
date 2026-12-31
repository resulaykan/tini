//! Klavyedeki ve kulaklıktaki medya tuşları, Windows'un ses göstergesindeki şarkı bilgisi.
//!
//! Tuşları kendimiz dinlemiyoruz; Windows'a "şu an ben çalıyorum" diyoruz, o da
//! basılan tuşu hangi uygulama çalıyorsa ona gönderiyor.

use windows::Foundation::{TypedEventHandler, Uri};
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, SystemMediaTransportControls,
    SystemMediaTransportControlsButton as Pressed,
    SystemMediaTransportControlsButtonPressedEventArgs as PressedArgs,
};
use windows::Storage::Streams::RandomAccessStreamReference;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::core::{HSTRING, Ref, Result, factory};

use crate::api::Track;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Play,
    Pause,
    Next,
    Previous,
}

pub struct MediaKeys {
    controls: SystemMediaTransportControls,
}

impl MediaKeys {
    /// `on_press` Windows'un kendi thread'inden çağrılır.
    pub fn new(window: HWND, on_press: impl Fn(Button) + Send + 'static) -> Result<Self> {
        let interop: ISystemMediaTransportControlsInterop =
            factory::<SystemMediaTransportControls, _>()?;
        // SAFETY: pencere uygulama kapanana kadar yaşıyor; çağrı yalnızca kimliğini kullanıyor.
        let controls: SystemMediaTransportControls = unsafe { interop.GetForWindow(window)? };
        controls.SetIsPlayEnabled(true)?;
        controls.SetIsPauseEnabled(true)?;
        controls.SetIsNextEnabled(true)?;
        controls.SetIsPreviousEnabled(true)?;
        let handler = move |_: Ref<'_, _>, args: Ref<'_, PressedArgs>| {
            let button = match args.ok()?.Button()? {
                Pressed::Play => Button::Play,
                Pressed::Pause | Pressed::Stop => Button::Pause,
                Pressed::Next => Button::Next,
                Pressed::Previous => Button::Previous,
                _ => return Ok(()),
            };
            on_press(button);
            Ok(())
        };
        controls.ButtonPressed(&TypedEventHandler::new(handler))?;
        Ok(Self { controls })
    }

    pub fn show(&self, track: &Track) -> Result<()> {
        let display = self.controls.DisplayUpdater()?;
        display.ClearAll()?;
        display.SetType(MediaPlaybackType::Music)?;
        let song = display.MusicProperties()?;
        song.SetTitle(&HSTRING::from(&track.title))?;
        song.SetArtist(&HSTRING::from(&track.artist))?;
        song.SetAlbumTitle(&HSTRING::from(track.album.as_deref().unwrap_or_default()))?;
        if let Some(thumb) = &track.thumb {
            let address = Uri::CreateUri(&HSTRING::from(thumb))?;
            display.SetThumbnail(&RandomAccessStreamReference::CreateFromUri(&address)?)?;
        }
        display.Update()
    }

    /// `None`: hiçbir şey çalmıyor.
    pub fn set_playing(&self, playing: Option<bool>) -> Result<()> {
        self.controls.SetPlaybackStatus(match playing {
            Some(true) => MediaPlaybackStatus::Playing,
            Some(false) => MediaPlaybackStatus::Paused,
            None => MediaPlaybackStatus::Stopped,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use winit::platform::pump_events::EventLoopExtPumpEvents;
    use winit::platform::windows::EventLoopBuilderExtWindows;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use super::*;

    /// Gizli bir pencereyle Windows'a "çalıyorum" der ve 15 saniye basılan tuşları yazar.
    #[test]
    #[ignore = "dışarıdan tuş göndererek denenir"]
    fn listens_for_keys() {
        let mut events = winit::event_loop::EventLoop::builder().with_any_thread(true).build().unwrap();
        #[expect(deprecated, reason = "döngüyü çalıştırmadan pencere açmanın tek yolu")]
        let window = events
            .create_window(winit::window::Window::default_attributes().with_visible(false))
            .unwrap();
        let RawWindowHandle::Win32(handle) = window.window_handle().unwrap().as_raw() else { panic!() };
        let (tx, rx) = mpsc::channel();
        let window = HWND(handle.hwnd.get() as *mut _);
        let keys = MediaKeys::new(window, move |button| tx.send(button).unwrap()).unwrap();
        let track = Track { title: "Deneme".into(), artist: "Tını".into(), ..Track::default() };
        keys.show(&track).unwrap();
        keys.set_playing(Some(true)).unwrap();
        println!("hazir");
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(15) {
            #[expect(deprecated)]
            events.pump_events(Some(Duration::from_millis(50)), |_, _| {});
            while let Ok(button) = rx.try_recv() {
                println!("basildi: {button:?}");
                if matches!(button, Button::Play | Button::Pause) {
                    keys.set_playing(Some(button == Button::Play)).unwrap();
                }
            }
        }
    }
}
