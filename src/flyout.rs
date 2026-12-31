//! Menü çubuğu / sistem tepsisi penceresi.

#[cfg(windows)]
mod windows_impl {

    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::num::NonZeroUsize;
    use std::time::{Duration, Instant};

    use egui::{Context, Event, Key, Modifiers, PointerButton, RawInput, Rect, Ui, Vec2, ViewportId, pos2};
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::{PCWSTR, Result, w};

    use crate::raster::{Canvas, Renderer};
    use crate::theme::colors;
    use crate::{fonts, theme};

    /// Köşelerin yarıçapı; içeriğin çerçevesi de bunu kullanır.
    pub const RADIUS: f32 = 10.0;
    /// Gölgenin menünün dışına taştığı pay.
    const SHADOW: f32 = 20.0;
    /// Menüyle fare ve ekranın kenarı arasındaki boşluk.
    const GAP: f32 = 10.0;
    const OPENING: Duration = Duration::from_millis(130);
    const CLASS: PCWSTR = w!("TiniMenu");
    /// Fare pencereden çıktı (`Controls` bölümünü yalnızca bunun için açmaya değmez).
    const WM_MOUSELEAVE: u32 = 0x02A3;

    /// Pencere yordamının not ettikleri. Yerler pencerenin sol üstünden, pikselle.
    enum Heard {
        Moved([f32; 2]),
        Button([f32; 2], bool),
        Left,
        Key(Key, bool),
        /// Başka yere tıklandı.
        Dismissed,
        /// Yeni kare zamanı.
        Tick,
    }

    thread_local! {
        static HEARD: RefCell<Vec<Heard>> = const { RefCell::new(Vec::new()) };
    }

    /// Pencereden bağımsız çizim: içeriği egui ile hazırlayıp piksellere döker.
    struct Painter {
        ctx: Context,
        renderer: Renderer,
        pixels: Vec<u32>,
        size: [usize; 2],
        scale: f32,
    }

    impl Painter {
        fn new(scale: f32) -> Self {
            let ctx = Context::default();
            fonts::install(&ctx);
            theme::install(&ctx);
            // Bu kadar küçük pencerede ipucu balonu düğmelerin üstünü örter.
            ctx.all_styles_mut(|style| style.interaction.tooltip_delay = f32::INFINITY);
            // İkinci geçişte tıklamalar kaybolurdu.
            ctx.options_mut(|options| options.max_passes = NonZeroUsize::MIN);
            Self { ctx, renderer: Renderer::default(), pixels: Vec::new(), size: [0; 2], scale }
        }

        /// Bir kare çizer. Dönenler: içeriğin sonucu, piksel değişti mi, sonraki kare ne zaman.
        fn paint<R>(
            &mut self,
            size: Vec2,
            time: Duration,
            events: Vec<Event>,
            draw: impl FnOnce(&mut Ui) -> R,
        ) -> (R, bool, Duration) {
            let mut input = RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), size)),
                time: Some(time.as_secs_f64()),
                max_texture_side: Some(1024),
                focused: true,
                events,
                ..RawInput::default()
            };
            input.viewports.entry(ViewportId::ROOT).or_default().native_pixels_per_point = Some(self.scale);
            let (mut draw, mut result) = (Some(draw), None);
            let mut output = self.ctx.run_ui(input, |ui| {
                if let Some(draw) = draw.take() {
                    result = Some(draw(ui));
                }
            });
            let pixels = [size.x, size.y].map(|side| (side * self.scale).round() as usize);
            if pixels != self.size {
                self.size = pixels;
                self.pixels = vec![0; pixels[0] * pixels[1]];
                self.renderer.forget();
            }
            self.renderer.update_textures(&output.textures_delta);
            let damage = self.renderer.damage((pixels[0], pixels[1]), self.scale, output.shapes);
            if !damage.is_empty() {
                let primitives = self.ctx.tessellate(self.renderer.shapes_in(&damage), self.scale);
                let mut canvas = Canvas { pixels: &mut self.pixels, width: pixels[0], top: 0 };
                for area in &damage {
                    self.renderer.paint(&mut canvas, *area, colors().raised, self.scale, &primitives);
                }
            }
            self.renderer.free_textures(&output.textures_delta);
            output.textures_delta.clear();
            let next = output.viewport_output.values().map(|viewport| viewport.repaint_delay).min();
            (result.expect("egui her karede bir kez çizdirir"), !damage.is_empty(), next.unwrap_or(Duration::MAX))
        }
    }

    /// Bir pikselin yuvarlak köşeli kutuya uzaklığı; içeride eksi.
    fn distance([x, y]: [f32; 2], [width, height]: [f32; 2], radius: f32) -> f32 {
        let out = |at: f32, side: f32| (at - side / 2.0).abs() - (side / 2.0 - radius);
        let (dx, dy) = (out(x, width), out(y, height));
        dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius
    }

    /// Kutunun her yanına gölge payı eklenmiş resmin boyu ve o payın kendisi.
    fn framed([width, height]: [usize; 2], scale: f32) -> ([usize; 2], usize) {
        let margin = (SHADOW * scale).round() as usize;
        ([width + 2 * margin, height + 2 * margin], margin)
    }

    /// Çizilen kutuyu gölgesiyle birlikte, saydamlığı rengine çarpılmış piksellere yazar.
    fn compose(content: &[u32], size: [usize; 2], scale: f32, dark: bool, to: &mut [u32]) {
        let ([width, _], margin) = framed(size, scale);
        let box_size = size.map(|side| side as f32);
        let strongest = if dark { 0.5 } else { 0.26 };
        for (i, pixel) in to.iter_mut().enumerate() {
            let (x, y) = ((i % width).wrapping_sub(margin), (i / width).wrapping_sub(margin));
            let at = [x, y].map(|at| at as isize as f32 + 0.5);
            let inside = (0.5 - distance(at, box_size, RADIUS * scale)).clamp(0.0, 1.0);
            // Gölge biraz aşağı kayık; kenardan uzaklaştıkça yumuşakça sönüyor.
            let below = distance([at[0], at[1] - 4.0 * scale], box_size, RADIUS * scale);
            let fade = (1.0 - below.max(0.0) / ((SHADOW - 4.0) * scale)).max(0.0);
            let shadow = strongest * fade * fade * fade * (1.0 - inside);
            let color = if x < size[0] && y < size[1] { content[y * size[0] + x] } else { 0 };
            let part = |shift: u32| ((color >> shift & 0xFF) as f32 * inside).round() as u32;
            let alpha = ((inside + shadow) * 255.0).round() as u32;
            *pixel = alpha << 24 | part(16) << 16 | part(8) << 8 | part(0);
        }
    }

    /// Menünün sol üst köşesi: farenin üstünde ortalı, ama ekranın kullanılabilir alanından taşmadan.
    /// Simge ekranın üst yarısındaysa altına açılır.
    fn place(at: [i32; 2], size: [i32; 2], work: RECT, gap: i32) -> [i32; 2] {
        let fit = |start: i32, side: i32, from: i32, to: i32| start.min(to - gap - side).max(from + gap);
        let low = at[1] > (work.top + work.bottom) / 2;
        let top = if low { at[1] - gap - size[1] } else { at[1] + gap };
        [
            fit(at[0] - size[0] / 2, size[0], work.left, work.right),
            fit(top, size[1], work.top, work.bottom),
        ]
    }

    /// Windows'un pencereye basacağı resim.
    struct Bitmap {
        dc: HDC,
        handle: HBITMAP,
        before: HGDIOBJ,
        pixels: *mut u32,
        size: [usize; 2],
    }

    impl Bitmap {
        fn new(size: [usize; 2]) -> Result<Self> {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: size[0] as i32,
                    biHeight: -(size[1] as i32), // eksi: ilk satır en üstteki
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..BITMAPINFOHEADER::default()
                },
                ..BITMAPINFO::default()
            };
            let mut pixels: *mut c_void = std::ptr::null_mut();
            // SAFETY: `info` ve `pixels` çağrı boyunca yaşıyor; alınan her şey `drop`ta geri veriliyor.
            unsafe {
                let handle = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut pixels, None, 0)?;
                let dc = CreateCompatibleDC(None);
                let before = SelectObject(dc, handle.into());
                Ok(Self { dc, handle, before, pixels: pixels.cast(), size })
            }
        }

        fn pixels(&mut self) -> &mut [u32] {
            // SAFETY: Windows bu boyda, piksel başına 4 baytlık yer ayırdı; `self` yaşadıkça geçerli.
            unsafe { std::slice::from_raw_parts_mut(self.pixels, self.size[0] * self.size[1]) }
        }
    }

    impl Drop for Bitmap {
        fn drop(&mut self) {
            // SAFETY: üçü de `new`de alındı, başka kimse kullanmıyor.
            unsafe {
                SelectObject(self.dc, self.before);
                let _ = DeleteDC(self.dc);
                let _ = DeleteObject(self.handle.into());
            }
        }
    }

    pub struct Flyout {
        window: HWND,
        painter: Painter,
        bitmap: Option<Bitmap>,
        /// Farenin açılırkenki yeri ve o ekranın kullanılabilir alanı.
        at: [i32; 2],
        work: RECT,
        since: Instant,
        opening: Duration,
        shown: bool,
    }

    impl Flyout {
        /// `owner` görünmez olabilir; o kapanırsa bu da kapanır.
        pub fn open(owner: HWND, at: POINT) -> Result<Self> {
            HEARD.take();
            // SAFETY: gösterilen yapılar çağrılar boyunca yaşıyor; yordam yalnızca bu thread'de çalışır.
            unsafe {
                let program = GetModuleHandleW(None)?;
                let class = WNDCLASSW {
                    lpfnWndProc: Some(hear),
                    hInstance: program.into(),
                    lpszClassName: CLASS,
                    hCursor: LoadCursorW(None, IDC_ARROW)?,
                    ..WNDCLASSW::default()
                };
                RegisterClassW(&class); // ikinci kez kaydedilirse hata veriyor, sorun değil
                let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
                let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                GetMonitorInfoW(monitor, &mut info).ok()?;
                let (mut dpi, mut same) = (96, 96);
                let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
                let style = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
                let window = CreateWindowExW(
                    style, CLASS, w!("Tını"), WS_POPUP, at.x, at.y, 0, 0, Some(owner), None, Some(program.into()), None,
                )?;
                // Windows'ta animasyonlar kapatıldıysa menü de bir anda belirsin.
                let mut animated = windows::core::BOOL(1);
                let to = Some((&raw mut animated).cast());
                let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, to, Default::default());
                Ok(Self {
                    window,
                    painter: Painter::new(dpi as f32 / 96.0),
                    bitmap: None,
                    at: [at.x, at.y],
                    work: info.rcWork,
                    since: Instant::now(),
                    opening: if animated.as_bool() { OPENING } else { Duration::ZERO },
                    shown: false,
                })
            }
        }

        pub fn ctx(&self) -> &Context {
            &self.painter.ctx
        }

        pub fn scale(&self) -> f32 {
            self.painter.scale
        }

        /// Pencereye bir şey geldi mi? Gelmediyse çizmeye gerek yok.
        pub fn heard_something(&self) -> bool {
            HEARD.with_borrow(|heard| !heard.is_empty())
        }

        /// Gelenleri işleyip içeriği çizer. `None`: menü kapanmak istiyor.
        pub fn frame<R>(&mut self, size: Vec2, draw: impl FnOnce(&mut Ui) -> R) -> Option<R> {
            let margin = framed([0; 2], self.painter.scale).1 as f32;
            let mut events = Vec::new();
            for heard in HEARD.take() {
                let place = |[x, y]: [f32; 2]| pos2(x - margin, y - margin) / self.painter.scale;
                match heard {
                    Heard::Moved(at) => events.push(Event::PointerMoved(place(at))),
                    Heard::Button(at, pressed) => {
                        let pos = place(at);
                        // Gölgeye basmak menünün dışına basmaktır.
                        if pressed && !Rect::from_min_size(pos2(0.0, 0.0), size).contains(pos) {
                            return None;
                        }
                        let (button, modifiers) = (PointerButton::Primary, Modifiers::NONE);
                        events.push(Event::PointerButton { pos, button, pressed, modifiers });
                    }
                    Heard::Left => events.push(Event::PointerGone),
                    Heard::Dismissed | Heard::Key(Key::Escape, true) => return None,
                    Heard::Key(key, pressed) => {
                        let nothing = self.painter.ctx.memory(|memory| memory.focused().is_none());
                        let arrow = [Key::ArrowDown, Key::ArrowUp, Key::ArrowLeft, Key::ArrowRight].contains(&key);
                        // Seçili bir şey yokken ok tuşu ilkini seçsin.
                        let key = if nothing && arrow { Key::Tab } else { key };
                        let (repeat, modifiers) = (false, Modifiers::NONE);
                        events.push(Event::Key { key, physical_key: None, pressed, repeat, modifiers });
                    }
                    Heard::Tick => {}
                }
            }
            let age = self.since.elapsed();
            let (result, painted, next) = self.painter.paint(size, age, events, draw);
            let opening = age < self.opening;
            if painted || !self.shown || opening {
                // Çizilemezse eski kare kalır; menü yine de çalışır.
                let _ = self.present(age, painted);
            }
            let wait = if opening { Duration::ZERO } else { next };
            // SAFETY: pencere bize ait; sayaç onunla birlikte yok olur.
            unsafe {
                if wait < Duration::from_secs(60) {
                    SetTimer(Some(self.window), 1, wait.as_millis() as u32, None);
                } else {
                    let _ = KillTimer(Some(self.window), 1);
                }
            }
            Some(result)
        }

        /// Pikselleri pencereye basar; ilk seferinde pencereyi de gösterip öne alır.
        fn present(&mut self, age: Duration, painted: bool) -> Result<()> {
            let (scale, content) = (self.painter.scale, self.painter.size);
            let ([width, height], margin) = framed(content, scale);
            let resized = self.bitmap.as_ref().is_none_or(|bitmap| bitmap.size != [width, height]);
            if resized {
                self.bitmap = Some(Bitmap::new([width, height])?);
            }
            let Some(bitmap) = &mut self.bitmap else { return Ok(()) };
            if painted || resized {
                compose(&self.painter.pixels, content, scale, colors().dark, bitmap.pixels());
            }
            let done = age.as_secs_f32() / self.opening.as_secs_f32().max(f32::EPSILON);
            let done = egui::emath::easing::cubic_out(done.min(1.0));
            let gap = (GAP * scale).round() as i32;
            let [left, top] = place(self.at, content.map(|side| side as i32), self.work, gap);
            // Simgeden doğru birkaç piksel kayarak gelsin.
            let away = if top < self.at[1] { 1.0 } else { -1.0 };
            let slide = ((1.0 - done) * 8.0 * scale * away).round() as i32;
            let to = POINT { x: left - margin as i32, y: top + slide - margin as i32 };
            let size = SIZE { cx: width as i32, cy: height as i32 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                SourceConstantAlpha: (done * 255.0).round() as u8,
                AlphaFormat: AC_SRC_ALPHA as u8,
                ..BLENDFUNCTION::default()
            };
            // SAFETY: gösterilen her şey çağrı boyunca yaşıyor, resim `size` boyunda.
            unsafe {
                UpdateLayeredWindow(
                    self.window, None, Some(&to), Some(&size), Some(bitmap.dc), Some(&POINT::default()),
                    COLORREF(0), Some(&blend), ULW_ALPHA,
                )?;
                if !std::mem::replace(&mut self.shown, true) {
                    let _ = ShowWindow(self.window, SW_SHOW);
                    // Öne geçmezsek başka yere tıklandığını öğrenemeyiz.
                    let _ = SetForegroundWindow(self.window);
                }
            }
            Ok(())
        }
    }

    impl Drop for Flyout {
        fn drop(&mut self) {
            // SAFETY: pencere bize ait; sahibiyle birlikte çoktan kapandıysa çağrı yalnızca hata döner.
            let _ = unsafe { DestroyWindow(self.window) };
        }
    }

    /// Mesaj döngüsü bir tur dönsün diye kuyruğa boş bir mesaj koyar.
    pub fn nudge(window: HWND) {
        // SAFETY: yalnızca kendi penceremize mesaj; kapandıysa hata döner, sorun değil.
        let _ = unsafe { PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0)) };
    }

    extern "system" fn hear(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        let note = |heard| {
            HEARD.with_borrow_mut(|all| all.push(heard));
            nudge(window);
        };
        let at = [l.0 as i16, (l.0 >> 16) as i16].map(f32::from);
        let key = || match VIRTUAL_KEY(w.0 as u16) {
            VK_ESCAPE => Some(Key::Escape),
            VK_UP => Some(Key::ArrowUp),
            VK_DOWN => Some(Key::ArrowDown),
            VK_LEFT => Some(Key::ArrowLeft),
            VK_RIGHT => Some(Key::ArrowRight),
            VK_TAB => Some(Key::Tab),
            VK_RETURN => Some(Key::Enter),
            VK_SPACE => Some(Key::Space),
            _ => None,
        };
        // SAFETY: çağrılar kendi penceremizle; bize gelen değerler olduğu gibi Windows'a gidiyor.
        unsafe {
            match message {
                WM_MOUSEMOVE => {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: window,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut track);
                    note(Heard::Moved(at));
                }
                // Sağ tuş da seçer, Windows menülerindeki gibi.
                WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
                    SetCapture(window);
                    note(Heard::Button(at, true));
                }
                WM_LBUTTONUP | WM_RBUTTONUP => {
                    let _ = ReleaseCapture();
                    note(Heard::Button(at, false));
                }
                // Tuş basılıyken "çıktı" dersek egui tıklamayı unutuyor; bırakıldığı yer zaten belli.
                WM_MOUSELEAVE if GetCapture() == window => {}
                WM_MOUSELEAVE => note(Heard::Left),
                WM_KEYDOWN | WM_KEYUP => {
                    if let Some(key) = key() {
                        note(Heard::Key(key, message == WM_KEYDOWN));
                    }
                }
                WM_TIMER => note(Heard::Tick),
                // Alt+F4 pencereyi elimizden almasın; `Flyout` düşünce kapanacak.
                WM_CLOSE => note(Heard::Dismissed),
                WM_ACTIVATE => {
                    if w.0 as u16 as u32 == WA_INACTIVE {
                        note(Heard::Dismissed);
                    }
                    return DefWindowProcW(window, message, w, l); // klavye odağını o veriyor
                }
                _ => return DefWindowProcW(window, message, w, l),
            }
        }
        LRESULT(0)
    }

    /// Menüyü penceresiz çizer; resimli denemeler için. Zeminin üstüne bindirilmiş pikseller döner.
    #[cfg(test)]
    pub fn picture(
        size: Vec2,
        scale: f32,
        ground: [u8; 3],
        events: Vec<Vec<Event>>,
        mut draw: impl FnMut(&mut Ui),
    ) -> image::RgbaImage {
        let mut painter = Painter::new(scale);
        for (i, events) in events.into_iter().enumerate() {
            painter.paint(size, Duration::from_millis(300 * i as u64), events, &mut draw);
        }
        let ([width, height], _) = framed(painter.size, scale);
        let mut pixels = vec![0; width * height];
        compose(&painter.pixels, painter.size, scale, colors().dark, &mut pixels);
        image::RgbaImage::from_fn(width as u32, height as u32, |x, y| {
            let pixel = pixels[y as usize * width + x as usize];
            let clear = 1.0 - (pixel >> 24) as f32 / 255.0;
            let part = |i: usize| (pixel >> (16 - 8 * i) & 0xFF) as u8 + (f32::from(ground[i]) * clear) as u8;
            image::Rgba([part(0), part(1), part(2), 255])
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const WORK: RECT = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };

        #[test]
        fn opens_beside_the_icon_and_stays_on_screen() {
            let size = [300, 226];
            // Görev çubuğu altta: çubuğun üstünde, sağ kenara yapışmadan.
            assert_eq!(place([1700, 1060], size, WORK, 10), [1550, 804]);
            assert_eq!(place([1900, 1060], size, WORK, 10), [1610, 804]);
            // Gizli simgeler kutusundan: farenin üstünde.
            assert_eq!(place([1700, 960], size, WORK, 10), [1550, 724]);
            // Görev çubuğu üstte ya da solda.
            let top = RECT { top: 40, bottom: 1080, ..WORK };
            assert_eq!(place([1700, 20], size, top, 10), [1550, 50]);
            let left = RECT { left: 62, bottom: 1080, ..WORK };
            assert_eq!(place([30, 1050], size, left, 10), [72, 814]);
            // İkinci ekran solda, yerleri eksi.
            let second = RECT { left: -1920, right: 0, ..WORK };
            assert_eq!(place([-20, 1060], size, second, 10), [-310, 804]);
        }

        #[test]
        fn corners_are_clear_and_shadow_fades() {
            let size = [120, 90];
            for scale in [1.0, 1.5] {
                let ([width, height], margin) = framed(size, scale);
                let mut pixels = vec![0; width * height];
                compose(&vec![0x0028_3040; size[0] * size[1]], size, scale, true, &mut pixels);
                let at = |x: usize, y: usize| pixels[y * width + x];
                assert_eq!(at(margin + 60, margin + 45), 0xFF28_3040, "ortası olduğu gibi");
                assert_eq!(at(margin + 60, margin), 0xFF28_3040, "kenarı da");
                assert!(at(margin, margin) >> 24 < 128, "köşe saydam");
                assert_eq!(at(margin, margin) & 0xFF_FFFF, 0, "köşede yalnızca gölge");
                let shadow = (0..margin).map(|i| at(margin + 60, margin + size[1] + i) >> 24).collect::<Vec<_>>();
                assert!(shadow[0] > 90 && shadow.is_sorted_by(|a, b| a >= b), "{shadow:?}");
                assert!(*shadow.last().unwrap() < 4, "gölge resmin kenarında kesilmemeli: {shadow:?}");
                assert_eq!(at(0, 0), 0);
                // Saydamlıkla çarpılmış renk saydamlıktan büyük olamaz.
                assert!(pixels.iter().all(|p| [16, 8, 0].iter().all(|s| p >> s & 0xFF <= p >> 24)));
            }
        }
    }
}

#[cfg(windows)]
pub use windows_impl::*;

#[cfg(not(windows))]
pub const RADIUS: f32 = 10.0;

#[cfg(all(test, not(windows)))]
pub fn picture(
    size: egui::Vec2,
    scale: f32,
    ground: [u8; 3],
    _events: Vec<Vec<egui::Event>>,
    _draw: impl FnMut(&mut egui::Ui),
) -> image::RgbaImage {
    let w = (size.x * scale).round().max(1.0) as u32;
    let h = (size.y * scale).round().max(1.0) as u32;
    image::RgbaImage::from_pixel(w, h, image::Rgba([ground[0], ground[1], ground[2], 255]))
}
