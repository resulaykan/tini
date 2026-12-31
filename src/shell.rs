//! Pencere ve olay döngüsü: winit (pencere) + egui (arayüz) + `raster` ya da `gpu` (çizim).
//!
//! Hazır `eframe` yerine bunu kullanıyoruz çünkü o ekran kartı sürücüsünü hep yüklüyor;
//! bizde kullanıcı ayarlardan isterse yükleniyor, pencere kapanmadan geçiliyor.
//! Döngü çoğu zaman uyur; yalnızca kullanıcı bir şey yaptığında, arka plandan haber
//! geldiğinde ya da arayüz "şu kadar sonra yine çiz" dediğinde uyanır.

use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::{Duration, Instant};

use egui::{Color32, Context, Pos2, Ui, ViewportCommand, ViewportId, ViewportInfo, ViewportState};
#[cfg(windows)]
use windows::Win32::Foundation::HWND;
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
#[cfg(windows)]
use windows::Win32::UI::Shell::ShellExecuteW;
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
#[cfg(windows)]
use windows::core::{HSTRING, w};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::ModifiersState;
#[cfg(target_os = "macos")]
use winit::platform::macos::WindowAttributesExtMacOS;
#[cfg(windows)]
use winit::platform::windows::WindowAttributesExtWindows;
#[cfg(any(windows, target_os = "macos"))]
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Icon, Window, WindowId};

#[cfg(windows)]
pub type NativeWindow = HWND;
#[cfg(target_os = "macos")]
pub type NativeWindow = *mut std::ffi::c_void;
#[cfg(not(any(windows, target_os = "macos")))]
pub type NativeWindow = ();

use crate::gpu::Gpu;
use crate::memory;
#[cfg(not(target_os = "macos"))]
use crate::raster::Canvas;
use crate::raster::Renderer;
#[cfg(target_os = "macos")]
use crate::strips::Strips;

/// İşlemciyle çizerken, animasyonlarda bile saniyede en çok ~60 kare.
const FRAME: Duration = Duration::from_millis(16);
/// Kaydırma ya da sürüklemeden sonra ekranın kendi hızında çizmeye devam edilen süre. Satır
/// parlaması gibi ufak animasyonlara 60 kare yetiyor; 144'ü boşuna işlemci yakıyordu.
const LIVELY: Duration = Duration::from_millis(400);
/// Fare hiçbir şeyin sınırını geçmeden dolaşıyorsa kareler bu kadar arayla yeter.
const IDLE_MOVE: Duration = Duration::from_millis(150);

pub struct Options {
    pub title: &'static str,
    pub size: [f64; 2],
    pub min_size: [f64; 2],
    pub icon: Option<Icon>,
    /// Pencereyi göstermeden, saatin yanında başla.
    pub quiet: bool,
}

/// Çizimi kimin yaptığı.
#[derive(Clone, Debug, PartialEq)]
pub enum Graphics {
    Cpu,
    /// Ekran kartının adıyla.
    Gpu(String),
    /// Ekran kartı istendi ama olmadı; işlemci çiziyor.
    Failed(String),
}

/// Uygulamanın kendi penceresinden istedikleri.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wish {
    /// Saklandığı ya da küçültüldüğü yerden öne gel.
    Show,
    Quit,
}

pub trait Screen {
    /// Arka plandan gelenleri işler. Pencere görünmüyorken de çağrılır.
    fn logic(&mut self, ctx: &Context);
    fn ui(&mut self, ui: &mut Ui);
    fn background(&self) -> Color32;
    fn wants_gpu(&self) -> bool;
    fn graphics_changed(&mut self, now: Graphics);
    fn window_created(&mut self, window: NativeWindow);
    /// Pencerenin geçen seferki yeri ve boyu.
    fn placement(&self) -> Option<memory::Window>;
    fn window_moved(&mut self, window: memory::Window);
    /// Kapatma düğmesi pencereyi yalnızca saklasın mı?
    fn stays_in_tray(&self) -> bool;
    fn wish(&mut self) -> Option<Wish>;
}

struct Repaint {
    after: Duration,
}

pub fn run<S: Screen>(options: Options, create: impl FnOnce(&Context) -> S) -> Result<(), String> {
    let event_loop = EventLoop::with_user_event().build().map_err(|e| e.to_string())?;
    let ctx = Context::default();
    #[cfg(windows)]
    let double_click = f64::from(unsafe { GetDoubleClickTime() }) / 1000.0;
    #[cfg(not(windows))]
    let double_click = 0.5;
    ctx.options_mut(|options| {
        // egui'de Ctrl+Q hazır geliyor; pencere yanlışlıkla kapanmasın.
        options.quit_shortcuts.clear();
        options.input_options.max_double_click_delay = double_click;
    });
    let proxy = event_loop.create_proxy();
    ctx.set_request_repaint_callback(move |info| {
        let _ = proxy.send_event(Repaint { after: info.delay });
    });
    let screen = create(&ctx);
    let mut shell = Shell {
        open: None,
        screen,
        ctx,
        options,
        renderer: Renderer::default(),
        info: ViewportInfo::default(),
        next_frame: None,
        last_frame: Instant::now(),
        pace: FRAME,
        lively: None,
        gpu_failed: false,
        expected_redraw: false,
        placement_dirty: false,
        placement: memory::Window { size: [0.0; 2], position: None, maximized: false },
        error: None,
    };
    event_loop.run_app(&mut shell).map_err(|e| e.to_string())?;
    shell.error.map_or(Ok(()), Err)
}

#[cfg(not(target_os = "macos"))]
type Surface = softbuffer::Surface<Rc<Window>, Rc<Window>>;
#[cfg(target_os = "macos")]
type Surface = Strips;

enum Output {
    Cpu(Surface),
    Gpu(Box<Gpu>),
}

struct Open {
    /// `None`: ilk kare henüz çizilmedi ya da ekran kartı az önce gitti.
    output: Option<Output>,
    input: egui_winit::State,
    window: Rc<Window>,
    size: (u32, u32),
    visible: bool,
    /// Kapatıldı ama uygulama saatin yanındaki simgede çalışmaya devam ediyor.
    hidden: bool,
    /// Başka pencereler bütünüyle örtüyor ya da ekran kilitli. Şimdilik yalnızca macOS söylüyor.
    covered: bool,
    /// İlk gösterilişinde ekranı kaplasın.
    maximize: bool,
}

impl Open {
    fn is_away(&self) -> bool {
        self.hidden || self.window.is_minimized() == Some(true)
    }

    /// Çizilse de kimse görmeyecek mi? Klavye ondaysa örtülü olsa da çiziliyor.
    fn is_unseen(&self) -> bool {
        self.is_away() || (self.covered && self.visible && !self.window.has_focus())
    }
}

struct Shell<S> {
    open: Option<Open>,
    screen: S,
    ctx: Context,
    options: Options,
    renderer: Renderer,
    info: ViewportInfo,
    next_frame: Option<Instant>,
    last_frame: Instant,
    /// İki kare arasındaki en kısa süre.
    pace: Duration,
    /// En son ne zaman kaydırıldı ya da sürüklendi?
    lively: Option<Instant>,
    /// Ekran kartı bir kez olmadıysa, ayar kapatılıp açılana kadar yeniden denenmez.
    gpu_failed: bool,
    /// Çizimi biz mi istedik, yoksa Windows mu (pencerenin üstü açıldı vb.)?
    expected_redraw: bool,
    /// Pencere taşındı ya da boyu değiştiyse konum okunur (macOS'ta her karede `is_zoomed` pahalı).
    placement_dirty: bool,
    /// Uygulamaya en son bildirilen yer ve boy.
    placement: memory::Window,
    error: Option<String>,
}

/// Bir ekranın yeri, boyu ve ölçeği.
struct Monitor {
    position: [i32; 2],
    size: [u32; 2],
    scale: f64,
}

/// Geçen seferki yer artık olmayabilir (ekran çıkarılmış, çözünürlük değişmiş); pencereyi
/// şimdiki ekranlardan birinin içine sığdırır. İlk ekran, asıl ekran.
fn fit(saved: memory::Window, monitors: &[Monitor], least: [f64; 2]) -> memory::Window {
    let middle_is_on = |monitor: &&Monitor| {
        saved.position.is_some_and(|position| {
            (0..2).all(|i| {
                let middle = f64::from(position[i]) + saved.size[i] * monitor.scale / 2.0;
                let start = f64::from(monitor.position[i]);
                (start..start + f64::from(monitor.size[i])).contains(&middle)
            })
        })
    };
    let home = monitors.iter().find(middle_is_on);
    let Some(monitor) = home.or(monitors.first()) else {
        return memory::Window { position: None, ..saved };
    };
    let size = [0, 1].map(|i| {
        let most = (f64::from(monitor.size[i]) / monitor.scale).max(least[i]);
        saved.size[i].clamp(least[i], most)
    });
    let position = saved.position.filter(|_| home.is_some()).map(|position| {
        [0, 1].map(|i| {
            let room = f64::from(monitor.size[i]) - size[i] * monitor.scale;
            let start = monitor.position[i];
            // Kenara yaslanan pencere görünmez çerçevesi kadar dışarı taşıyor, ona dokunma.
            position[i].clamp(start - 16, start.max(start + room as i32) + 16)
        })
    });
    memory::Window { size, position, ..saved }
}

impl<S: Screen> Shell<S> {
    fn create_window(&mut self, event_loop: &ActiveEventLoop) -> Result<Open, String> {
        let first = memory::Window { size: self.options.size, position: None, maximized: false };
        let main = event_loop.primary_monitor();
        let others = event_loop.available_monitors().filter(|monitor| Some(monitor) != main.as_ref());
        let monitor = |monitor: winit::monitor::MonitorHandle| Monitor {
            position: monitor.position().into(),
            size: monitor.size().into(),
            scale: monitor.scale_factor(),
        };
        let monitors = main.clone().into_iter().chain(others).map(monitor).collect::<Vec<_>>();
        let saved = self.screen.placement();
        self.placement = saved.map_or(first, |saved| fit(saved, &monitors, self.options.min_size));
        let [width, height] = self.placement.size;
        let [min_width, min_height] = self.options.min_size;
        let mut attributes = Window::default_attributes()
            .with_title(self.options.title)
            .with_inner_size(LogicalSize::new(width, height))
            .with_min_inner_size(LogicalSize::new(min_width, min_height))
            .with_window_icon(self.options.icon.clone())
            // İlk kare hazır olmadan gösterme, yoksa beyaz bir kutu yanıp söner.
            .with_visible(false);
        #[cfg(windows)]
        {
            attributes = attributes
                .with_decorations(false)
                .with_undecorated_shadow(true);
        }
        #[cfg(target_os = "macos")]
        {
            // macOS'ta şeffaf/gizli başlık çubuğu: doğal yuvarlak köşe, gölge ve kenardan boyutlandırma.
            attributes = attributes
                .with_decorations(true)
                .with_title_hidden(true)
                .with_titlebar_transparent(true)
                .with_titlebar_buttons_hidden(true)
                .with_fullsize_content_view(true);
        }
        if let Some([x, y]) = self.placement.position {
            attributes = attributes.with_position(PhysicalPosition::new(x, y));
        }
        let window = Rc::new(event_loop.create_window(attributes).map_err(|e| e.to_string())?);
        let input = egui_winit::State::new(
            self.ctx.clone(),
            ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            window.theme(), // Windows'un açık/koyu seçimi; değişince olay da geliyor
            Some(1024), // harf atlasının genişliği; küçük olunca bellekte az yer tutuyor
        );
        let maximize = self.placement.maximized;
        Ok(Open { output: None, input, window, size: (0, 0), visible: false, hidden: false, covered: false, maximize })
    }

    /// Ayara göre işlemci ya da ekran kartı çizicisini hazırlar; zaten doğruysa dokunmaz.
    fn choose_output(&mut self) -> Result<(), String> {
        let Some(open) = &mut self.open else { return Ok(()) };
        self.gpu_failed &= self.screen.wants_gpu();
        let gpu = self.screen.wants_gpu() && !self.gpu_failed;
        if matches!(
            (&open.output, gpu),
            (Some(Output::Gpu(_)), true) | (Some(Output::Cpu(_)), false)
        ) {
            return Ok(());
        }
        open.output = None; // yenisi pencereyi devralmadan eskisi bırakmalı
        open.size = (0, 0);
        self.pace = FRAME;
        self.renderer.forget();
        if gpu {
            match start_gpu(&open.window, &self.renderer) {
                Ok(gpu) => {
                    self.screen.graphics_changed(Graphics::Gpu(gpu.name.clone()));
                    open.output = Some(Output::Gpu(Box::new(gpu)));
                    self.pace = monitor_pace(&open.window);
                    return Ok(());
                }
                Err(e) => {
                    self.gpu_failed = true;
                    self.screen.graphics_changed(Graphics::Failed(e));
                }
            }
        } else if !self.gpu_failed {
            self.screen.graphics_changed(Graphics::Cpu);
        }
        #[cfg(target_os = "macos")]
        let surface = Strips::new(&open.window)?;
        #[cfg(not(target_os = "macos"))]
        let surface = {
            let context = softbuffer::Context::new(open.window.clone()).map_err(|e| e.to_string())?;
            softbuffer::Surface::new(&context, open.window.clone()).map_err(|e| e.to_string())?
        };
        open.output = Some(Output::Cpu(surface));
        Ok(())
    }

    fn schedule(&mut self, after: Duration) {
        let Some(at) = Instant::now().checked_add(after) else { return };
        let gpu = cfg!(target_os = "macos")
            && self.open.as_ref().is_some_and(|o| matches!(o.output, Some(Output::Gpu(_))));
        let lively = gpu || self.lively.is_some_and(|since| since.elapsed() < LIVELY);
        let pace = if lively { self.pace } else { self.pace.max(FRAME) };
        let at = at.max(self.last_frame + pace);
        self.next_frame = Some(self.next_frame.map_or(at, |next| next.min(at)));
    }

    /// Pencere taşındı ya da boyu değiştiyse uygulamaya bildirir.
    fn notice_placement(&mut self) {
        let Some(open) = self.open.as_ref().filter(|open| open.visible && !open.is_away()) else {
            return;
        };
        if cfg!(target_os = "macos") && matches!(open.output, Some(Output::Gpu(_))) {
            self.pace = monitor_pace(&open.window);
        }
        let mut now = self.placement;
        now.maximized = open.window.is_maximized();
        if !now.maximized {
            let size = open.window.inner_size().to_logical::<f64>(open.window.scale_factor());
            now.size = [size.width.round(), size.height.round()];
            now.position = open.window.outer_position().ok().map(Into::into);
        }
        if now != self.placement {
            self.placement = now;
            self.screen.window_moved(now);
        }
    }

    fn frame(&mut self, event_loop: &ActiveEventLoop) {
        self.draw(event_loop);
        if std::mem::take(&mut self.placement_dirty) {
            self.notice_placement();
        }
        match self.screen.wish() {
            Some(Wish::Show) => self.show(),
            Some(Wish::Quit) => event_loop.exit(),
            None => {}
        }
    }

    /// Kapatma düğmesine basıldı.
    fn close(&mut self, event_loop: &ActiveEventLoop) {
        self.notice_placement();
        let Some(open) = self.open.as_mut().filter(|_| self.screen.stays_in_tray()) else {
            return event_loop.exit();
        };
        open.window.set_visible(false);
        #[cfg(target_os = "macos")]
        crate::video::hide_overlay();
        open.hidden = true;
        open.output = None; // görünmeyen pencerenin resmi bellekte durmasın
        self.renderer.forget();
    }

    fn show(&mut self) {
        let Some(open) = &mut self.open else { return };
        if open.hidden {
            open.hidden = false;
            open.visible = false; // ilk kare çizilince görünür, yoksa boş kutu yanıp söner
        }
        if open.window.is_minimized() == Some(true) {
            open.window.set_minimized(false);
        }
        if open.visible {
            #[cfg(target_os = "macos")]
            unsafe {
                unsafe extern "C" {
                    fn tini_macos_activate_app();
                }
                tini_macos_activate_app();
            }
            open.window.focus_window();
        }
        self.schedule(Duration::ZERO);
    }

    fn draw(&mut self, event_loop: &ActiveEventLoop) {
        let away = self.open.as_ref().is_some_and(Open::is_unseen);
        if let Some(open) = self.open.as_mut().filter(|open| !away && open.maximize) {
            open.maximize = false;
            open.window.set_maximized(true);
        }
        if !away && let Err(e) = self.choose_output() {
            self.error = Some(e);
            return event_loop.exit();
        }
        let Some(open) = &mut self.open else { return };
        self.last_frame = Instant::now();
        self.next_frame = None;
        egui_winit::update_viewport_info(&mut self.info, &self.ctx, &open.window, false);
        let mut input = open.input.take_egui_input(&open.window);
        input.viewports.insert(ViewportId::ROOT, self.info.clone());

        let size = open.window.inner_size();
        let (Some(width), Some(height), false) =
            (NonZeroU32::new(size.width), NonZeroU32::new(size.height), away)
        else {
            #[cfg(target_os = "macos")]
            crate::video::hide_overlay();
            let output = self.ctx.run_logic(&input, |ctx| self.screen.logic(ctx));
            let commands = output.viewport_commands.into_values().flatten().collect();
            return self.obey(event_loop, commands);
        };

        let mut output = self.ctx.run_ui(input, |ui| {
            self.screen.logic(ui.ctx());
            self.screen.ui(ui);
        });
        open.input.handle_platform_output(&open.window, output.platform_output);
        self.renderer.update_textures(&output.textures_delta);
        let scale = output.pixels_per_point;
        let background = self.screen.background();
        let resized = open.size != (size.width, size.height);
        open.size = (size.width, size.height);
        if resized {
            self.renderer.forget();
        }
        let size = (size.width as usize, size.height as usize);

        if let Some(Output::Gpu(gpu)) = &mut open.output {
            let renderer = &mut self.renderer;
            let painted = gpu.update_textures(&output.textures_delta).and_then(|()| {
                gpu.resize(open.size)?;
                let damage = renderer.damage(size, scale, output.shapes);
                if damage.is_empty() {
                    return Ok(());
                }
                let primitives = self.ctx.tessellate(renderer.shapes_in(&damage), scale);
                gpu.paint(&damage, background, scale, &primitives)
            });
            gpu.free_textures(&output.textures_delta);
            #[cfg(target_os = "macos")]
            if gpu.take_missed() {
                self.renderer.forget();
                // Örtülü pencerede denemenin anlamı yok; açılınca zaten yeniden çiziliyor.
                if !open.covered {
                    self.ctx.request_repaint_after(FRAME);
                }
            }
            if let Err(e) = painted {
                // Sürücü güncellendi, kart uykuya geçti… Sonraki kareyi işlemci çizsin.
                self.gpu_failed = true;
                self.screen.graphics_changed(Graphics::Failed(e.to_string()));
                open.output = None;
                self.ctx.request_repaint();
            }
        } else if let Some(Output::Cpu(surface)) = &mut open.output {
            #[cfg(target_os = "macos")]
            {
                let _ = (width, height);
                if resized {
                    surface.resize(open.size, open.window.scale_factor());
                }
                let damage = self.renderer.damage(size, scale, output.shapes);
                if !damage.is_empty() {
                    let primitives = self.ctx.tessellate(self.renderer.shapes_in(&damage), scale);
                    let renderer = &self.renderer;
                    let painted = surface.draw(&damage, |canvas, area| {
                        renderer.paint(canvas, area, background, scale, &primitives);
                    });
                    if !painted {
                        self.renderer.forget();
                    }
                }
            }
            #[cfg(not(target_os = "macos"))]
            {
                if resized && let Err(e) = surface.resize(width, height) {
                    self.error = Some(e.to_string());
                    return event_loop.exit();
                }
                let Ok(mut buffer) = surface.buffer_mut() else { return };
                if buffer.age() != 1 {
                    self.renderer.forget(); // tamponda önceki kare yok
                }
                let damage = self.renderer.damage(size, scale, output.shapes);
                if !damage.is_empty() {
                    let shapes = self.renderer.shapes_in(&damage);
                    let primitives = self.ctx.tessellate(shapes, scale);
                    let mut canvas = Canvas { pixels: &mut buffer, width: size.0, top: 0 };
                    for area in &damage {
                        self.renderer.paint(&mut canvas, *area, background, scale, &primitives);
                    }
                    let changed = damage.iter().map(|area| softbuffer::Rect {
                        x: area.x0 as u32,
                        y: area.y0 as u32,
                        width: NonZeroU32::new((area.x1 - area.x0) as u32).unwrap_or(width),
                        height: NonZeroU32::new((area.y1 - area.y0) as u32).unwrap_or(height),
                    });
                    if buffer.present_with_damage(&changed.collect::<Vec<_>>()).is_err() {
                        self.renderer.forget();
                    }
                }
            }
        }
        self.renderer.free_textures(&output.textures_delta);
        output.textures_delta.clear();
        if !open.visible {
            open.visible = true;
            open.window.set_visible(true);
            open.window.focus_window();
        }

        for viewport in output.viewport_output.into_values() {
            self.schedule(viewport.repaint_delay);
            self.obey(event_loop, viewport.commands);
        }
    }

    /// Arayüzün pencereden istedikleri: kapat, küçült, sürükle…
    fn obey(&mut self, event_loop: &ActiveEventLoop, commands: Vec<ViewportCommand>) {
        let Some(open) = &self.open else { return };
        if commands.contains(&ViewportCommand::Close) {
            return self.close(event_loop);
        }
        #[cfg(target_os = "macos")]
        let commands: Vec<ViewportCommand> = {
            let mut want_drag = false;
            let rest = commands
                .into_iter()
                .filter(|cmd| {
                    if matches!(cmd, ViewportCommand::StartDrag) {
                        want_drag = true;
                        false
                    } else {
                        true
                    }
                })
                .collect();
            if want_drag {
                unsafe {
                    unsafe extern "C" {
                        fn tini_macos_start_window_drag();
                    }
                    tini_macos_start_window_drag();
                }
            }
            rest
        };
        let mut ignored = Vec::new();
        egui_winit::process_viewport_commands(
            &self.ctx,
            &mut self.info,
            commands,
            &open.window,
            &mut ignored,
        );
    }
}

/// Windows'ta Ctrl+Alt, AltGr demek: Türkçe klavyede Ctrl+Alt+Q da "@" yazar. winit sağdaki
/// AltGr'yi kendisi ayıklıyor; soldaki ikisini biz ayıklamazsak egui harfi yazmaz, kısayol sanar.
fn without_alt_graph(held: ModifiersState) -> ModifiersState {
    let alt_graph = ModifiersState::CONTROL | ModifiersState::ALT;
    if held.contains(alt_graph) { held - alt_graph } else { held }
}

/// Fare `to`ya gelince ekranda bir şey değişebilir mi? Bir düğmenin ya da satırın sınırını
/// geçmediyse değişmez, kareyi hemen hesaplamaya gerek yok.
fn crosses(state: &ViewportState, to: Option<Pos2>) -> bool {
    /// egui bu kadar yakındaki düğmeyi de tıklanmış sayıyor; pencere kenarının tutma payı da bu.
    const REACH: f32 = 6.0;
    let pointer = &state.input.pointer;
    let (Some(from), Some(to)) = (pointer.latest_pos(), to) else { return true };
    if pointer.any_down() || !state.input.content_rect().shrink(REACH).contains(to) {
        return true;
    }
    state.prev_pass.widgets.layers().flat_map(|(_, widgets)| widgets).any(|widget| {
        let area = widget.interact_rect;
        let inside = area.contains(to);
        inside != area.contains(from)
            || !inside && widget.sense.interactive() && area.expand(REACH).contains(to)
    })
}

/// Adresi kullanıcının tarayıcısında açar.
pub fn browse(address: &str) {
    #[cfg(windows)]
    {
        let address = HSTRING::from(address);
        // SAFETY: bütün yazılar çağrı bitene kadar yaşıyor. Açılamazsa yapacak bir şey yok.
        unsafe { ShellExecuteW(None, w!("open"), &address, None, None, SW_SHOWNORMAL) };
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("/usr/bin/open").arg(address).spawn();
    }
}

#[cfg(windows)]
fn native_window(window: &Window) -> Result<NativeWindow, String> {
    match window.window_handle().map_err(|e| e.to_string())?.as_raw() {
        RawWindowHandle::Win32(handle) => Ok(HWND(handle.hwnd.get() as *mut _)),
        _ => Err("pencere tanınmadı".into()),
    }
}

#[cfg(target_os = "macos")]
fn native_window(window: &Window) -> Result<NativeWindow, String> {
    match window.window_handle().map_err(|e| e.to_string())?.as_raw() {
        RawWindowHandle::AppKit(handle) => Ok(handle.ns_view.as_ptr()),
        _ => Err("pencere tanınmadı".into()),
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn native_window(_window: &Window) -> Result<NativeWindow, String> {
    Ok(())
}

/// Ekranın gerçek yenileme hızına (60 / 120 / 144 / 165 Hz) uygun kare aralığı.
fn monitor_pace(window: &Window) -> Duration {
    #[cfg(target_os = "macos")]
    {
        if let Ok(ns_view) = native_window(window) {
            unsafe extern "C" {
                fn tini_macos_screen_max_fps(ns_view: *mut std::ffi::c_void) -> i32;
            }
            let fps = unsafe { tini_macos_screen_max_fps(ns_view) };
            if fps >= 30 {
                return Duration::from_secs_f64(1.0 / f64::from(fps));
            }
        }
    }
    let rate = window.current_monitor().and_then(|m| m.refresh_rate_millihertz()).unwrap_or(60_000);
    Duration::from_secs_f64(1000.0 / f64::from(rate.max(30_000)))
}

pub(crate) fn start_gpu(window: &Window, renderer: &Renderer) -> Result<Gpu, String> {
    let mut gpu = Gpu::new(native_window(window)?).map_err(|e| e.to_string())?;
    for (id, image, smooth) in renderer.images() {
        gpu.upload(id, image, smooth).map_err(|e| e.to_string())?;
    }
    Ok(gpu)
}

impl<S: Screen> ApplicationHandler<Repaint> for Shell<S> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.open.is_some() {
            return;
        }
        match self.create_window(event_loop) {
            Ok(mut open) => {
                if let Ok(window) = native_window(&open.window) {
                    self.screen.window_created(window);
                }
                // Simge konamadıysa sessiz başlamak, görünmez kalmak olurdu.
                open.hidden = self.options.quiet && self.screen.stays_in_tray();
                self.open = Some(open);
                self.frame(event_loop); // görünmez pencereye RedrawRequested gelmez
            }
            Err(e) => {
                self.error = Some(e);
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, repaint: Repaint) {
        self.schedule(repaint.after);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        if let WindowEvent::RedrawRequested = event {
            let expected = std::mem::take(&mut self.expected_redraw);
            #[cfg(not(target_os = "macos"))]
            if !expected {
                self.renderer.forget();
            }
            #[cfg(target_os = "macos")]
            let _ = expected;
            return self.frame(event_loop);
        }
        let event = match event {
            WindowEvent::ModifiersChanged(held) => {
                WindowEvent::ModifiersChanged(without_alt_graph(held.state()).into())
            }
            event => event,
        };
        let Some(open) = &mut self.open else { return };
        let response = open.input.on_window_event(&open.window, &event);
        match event {
            WindowEvent::CloseRequested => self.close(event_loop),
            WindowEvent::Moved(_) => self.placement_dirty = true,
            WindowEvent::Occluded(covered) => {
                open.covered = covered;
                self.schedule(Duration::ZERO);
            }
            // Kenardan çekerken içerik pencereyle birlikte büyüsün.
            WindowEvent::Resized(_) => {
                self.placement_dirty = true;
                self.frame(event_loop);
            }
            WindowEvent::CursorMoved { .. } if response.repaint => {
                let to = open.input.egui_input().events.iter().rev().find_map(|event| match event {
                    egui::Event::PointerMoved(to) => Some(*to),
                    _ => None,
                });
                let look = |v: &ViewportState| (v.input.pointer.any_down(), crosses(v, to));
                let (dragging, crossed) = self.ctx.viewport_for(ViewportId::ROOT, look);
                if dragging {
                    self.lively = Some(Instant::now());
                }
                self.schedule(if crossed { Duration::ZERO } else { IDLE_MOVE });
            }
            _ if response.repaint => {
                if let WindowEvent::MouseWheel { .. } = event {
                    self.lively = Some(Instant::now());
                }
                self.schedule(Duration::ZERO);
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let wait = match self.next_frame {
            Some(at) if at <= Instant::now() => {
                self.next_frame = None;
                match &self.open {
                    // Görünmeyen pencereye RedrawRequested gelmez, onu kendimiz çağırıyoruz.
                    Some(open) if !open.is_unseen() && open.visible => {
                        self.expected_redraw = true;
                        open.window.request_redraw();
                    }
                    _ => self.frame(event_loop),
                }
                ControlFlow::Wait
            }
            Some(at) => ControlFlow::WaitUntil(at),
            None => ControlFlow::Wait,
        };
        event_loop.set_control_flow(wait);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_and_alt_together_write_letters() {
        const CTRL: ModifiersState = ModifiersState::CONTROL;
        const ALT: ModifiersState = ModifiersState::ALT;
        const SHIFT: ModifiersState = ModifiersState::SHIFT;
        assert_eq!(without_alt_graph(CTRL | ALT), ModifiersState::empty());
        assert_eq!(without_alt_graph(CTRL | ALT | SHIFT), SHIFT);
        for alone in [CTRL, ALT, CTRL | SHIFT, ModifiersState::empty()] {
            assert_eq!(without_alt_graph(alone), alone);
        }
    }
}
