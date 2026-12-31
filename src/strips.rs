//! macOS'ta çizilen pikselleri pencereye taşır.
//!
//! softbuffer burada her karede bütün pencereyi yeni bir resme kopyalıyor, macOS da o resmin
//! kendi kopyalarını tutuyor; Retina ekranda pencerenin tek kopyası 20 MB. Biz pencereyi yatay
//! şeritlere bölüp macOS'un kopyalamadan gösterdiği ortak belleğe (IOSurface) çiziyoruz: her
//! şeridin bir kopyası var, bir şey değişince de yalnızca ona değen şeritler yenileniyor.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::slice;

use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use crate::raster::{Area, Canvas};

/// Bir şeridin piksel yüksekliği.
const HEIGHT: i32 = 256;

pub struct Strips {
    bridge: NonNull<c_void>,
    width: i32,
    height: i32,
}

impl Strips {
    pub fn new(window: &Window) -> Result<Self, String> {
        let handle = window.window_handle().map_err(|e| e.to_string())?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return Err("pencere tanınmadı".into());
        };
        // SAFETY: görünüm az önce winit'ten alındı ve yaşıyor; köprü ona zayıf bağ tutuyor.
        let bridge = unsafe { tini_macos_strips_new(handle.ns_view.as_ptr()) };
        let bridge = NonNull::new(bridge).ok_or("pencereye çizilemiyor")?;
        Ok(Self { bridge, width: 0, height: 0 })
    }

    /// Pencerenin piksel boyu değişti. Ardından gelen `draw` her yeri çizmeli.
    pub fn resize(&mut self, (width, height): (u32, u32), scale: f64) {
        (self.width, self.height) = (width as i32, height as i32);
        // SAFETY: köprü `self` yaşadıkça geçerli.
        unsafe { tini_macos_strips_resize(self.bridge.as_ptr(), width, height, HEIGHT as u32, scale) };
    }

    /// Değişen bölgeleri `paint` ile çizip ekrana yollar. `false`: bellek alınamadı, her yer
    /// yeniden çizilmeli.
    pub fn draw(&mut self, damage: &[Area], mut paint: impl FnMut(&mut Canvas<'_>, Area)) -> bool {
        let mut done = true;
        for (index, (strip, parts)) in split(self.width, self.height, damage).enumerate() {
            // Baştan sona çizilecek yere eskisini kopyalamak boşuna; köprü en büyüğünü bilsin.
            let Some(fresh) = parts.iter().copied().max_by_key(Area::size) else { continue };
            let changed = parts.iter().copied().fold(fresh, Area::union);
            let edges = |area: Area| [area.x0, area.y0 - strip.y0, area.x1, area.y1 - strip.y0];
            let (changed, fresh) = (edges(changed), edges(fresh));
            let mut stride = 0;
            // SAFETY: `index` şerit sayısından küçük, öbürleri çağrı boyunca yaşıyor.
            let start = unsafe {
                tini_macos_strips_lock(self.bridge.as_ptr(), index, &changed, &fresh, &mut stride)
            };
            if start.is_null() {
                done = false;
                continue;
            }
            // SAFETY: köprü `present`e kadar bu şeridi yalnızca bize ayırdı; `HEIGHT` satırı var.
            let pixels = unsafe { slice::from_raw_parts_mut(start, stride * HEIGHT as usize) };
            let mut canvas = Canvas { pixels, width: stride, top: strip.y0 };
            for part in parts {
                paint(&mut canvas, part);
                canvas.make_opaque(part);
            }
        }
        // SAFETY: yukarıdaki dilimlerin hiçbiri artık kullanılmıyor.
        unsafe { tini_macos_strips_present(self.bridge.as_ptr()) };
        done
    }
}

impl Drop for Strips {
    fn drop(&mut self) {
        // SAFETY: köprüyü bir kez, burada bırakıyoruz.
        unsafe { tini_macos_strips_free(self.bridge.as_ptr()) };
    }
}

/// Pencerenin şeritleri ve her birinin içinde kalan değişmiş parçalar.
fn split(width: i32, height: i32, damage: &[Area]) -> impl Iterator<Item = (Area, Vec<Area>)> {
    (0..height).step_by(HEIGHT as usize).map(move |y0| {
        let strip = Area { x0: 0, y0, x1: width, y1: (y0 + HEIGHT).min(height) };
        let parts = damage.iter().map(|area| area.intersect(strip));
        (strip, parts.filter(|part| !part.is_empty()).collect())
    })
}

unsafe extern "C" {
    fn tini_macos_strips_new(view: *mut c_void) -> *mut c_void;
    fn tini_macos_strips_resize(strips: *mut c_void, width: u32, height: u32, strip: u32, scale: f64);
    fn tini_macos_strips_lock(
        strips: *mut c_void,
        index: usize,
        changed: *const [i32; 4],
        fresh: *const [i32; 4],
        stride: *mut usize,
    ) -> *mut u32;
    fn tini_macos_strips_present(strips: *mut c_void);
    fn tini_macos_strips_free(strips: *mut c_void);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_touched_strips_are_drawn() {
        let area = |x0, y0, x1, y1| Area { x0, y0, x1, y1 };
        let strips = split(100, 600, &[area(10, 250, 20, 260), area(0, 512, 100, 600)]).collect::<Vec<_>>();
        assert_eq!(strips, [
            (area(0, 0, 100, 256), vec![area(10, 250, 20, 256)]),
            (area(0, 256, 100, 512), vec![area(10, 256, 20, 260)]),
            (area(0, 512, 100, 600), vec![area(0, 512, 100, 600)]),
        ]);
        let progress = [area(0, 0, 100, 3)];
        assert_eq!(split(100, 600, &progress).filter(|(_, parts)| parts.is_empty()).count(), 2);
    }
}
