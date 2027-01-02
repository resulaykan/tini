//! Klibi Windows'un kendi oynatıcısı (`MediaPlayer`) ekran kartıyla çözüyor; görüntüsünü de
//! Windows kendisi koyuyor, biz tek piksel kopyalamıyoruz.
//!
//! Görüntünün yeri, asıl pencerenin içine açılan küçük bir pencere. Tıklamalar altındaki
//! arayüze gitsin diye fareye kendini saydam tanıtıyor.
//!
//! Parçaları oynatıcı değil biz indiriyoruz (`Feed`): `stream.rs`deki sunucu yarışı burada da
//! işe yarıyor, ulaşılamayan sunucunun yerine yedeği geçiyor.
//!
//! Klip kapanınca hepsi bırakılıyor.

use std::cell::{Cell, OnceCell, RefCell};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use egui::Rect;
use windows::Foundation::{Size, TimeSpan, TypedEventHandler, Uri};
use windows::Media::Core::MediaSource;
use windows::Media::Playback::{IMediaPlaybackSource, MediaPlaybackItem, MediaPlayer, MediaPlayerSurface};
use windows::Media::Streaming::Adaptive::{
    AdaptiveMediaSource, AdaptiveMediaSourceCreationStatus, AdaptiveMediaSourceDownloadRequestedEventArgs,
};
use windows::Storage::Streams::{DataWriter, IBuffer, InMemoryRandomAccessStream};
use windows::System::DispatcherQueueController;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionBrush, CompositionRoundedRectangleGeometry, Compositor, SpriteVisual, Visual,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, RGN_DIFF, SetWindowRgn,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HTTRANSPARENT, RegisterClassW, SW_HIDE, SWP_NOACTIVATE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowPos, ShowWindow, WM_NCHITTEST, WNDCLASSW, WS_CHILD,
    WS_EX_NOREDIRECTIONBITMAP,
};
use windows::core::{HSTRING, Interface, PCWSTR, Result, w};
use windows_numerics::Vector2;

use super::{ResolvedVideo, Scene, Status};
use crate::{resolver, stream};

const CLASS: PCWSTR = w!("TiniClip");
/// Köşelerin yarıçapı; altındaki çerçeveyle aynı.
const RADIUS: f32 = 12.0;
/// Üstündeki menülerin köşesi.
const HOLE_RADIUS: f32 = 6.0;
/// Klip sesten bundan fazla ayrılırsa oraya atlar…
const JUMP: f64 = 0.6;
/// …azıcık ayrılırsa hızı belli belirsiz değişip yetişir; görüntü takılmaz.
const DRIFT: f64 = 0.03;
/// Atlama bu sürede bitmezse yenisi denenir.
const PATIENCE: Duration = Duration::from_secs(4);
/// Klip bu sürede açılmazsa "Tekrar dene" çıkar.
const TOO_LONG: Duration = Duration::from_secs(15);

thread_local! {
    /// `Compositor` bunsuz açılmıyor; her thread'e bir kez kurulabiliyor.
    static QUEUE: OnceCell<DispatcherQueueController> = const { OnceCell::new() };
}

/// Yalnızca arayüz thread'inden çağrılır.
#[derive(Default)]
pub struct VideoPlayer {
    url: Option<String>,
    /// Açılamadıysa (Windows'un medya parçaları eksikse) yok.
    clip: Option<Clip>,
}

struct Clip {
    player: MediaPlayer,
    stage: Stage,
    feed: Arc<Feed>,
    born: Instant,
    jumped: Cell<Option<Instant>>,
    rate: Cell<f64>,
    playing: Cell<bool>,
}

/// Arka planda indiren tarafla ortak olanlar.
struct Feed {
    agent: ureq::Agent,
    user_agent: String,
    /// Klip kapandı; yeni parça indirilmesin.
    gone: AtomicBool,
    status: AtomicU8,
    /// Açılınca gidilecek saniye (`f64`ün bitleri); ses o sırada ilerliyor.
    wanted: AtomicU64,
    source: Mutex<Option<AdaptiveMediaSource>>,
}

impl VideoPlayer {
    pub fn load(&mut self, window: HWND, agent: &ureq::Agent, video: &ResolvedVideo, start: f64) {
        if self.url.as_deref() == Some(&video.url) {
            return;
        }
        self.stop();
        self.url = Some(video.url.clone());
        self.clip = Clip::open(window, agent, video, start).ok();
    }

    pub fn sync(&self, scene: &Scene) {
        if let Some(clip) = &self.clip {
            // Görüntü bir kareliğine şaşsa da sonraki çağrıda yeniden deneniyor.
            let _ = clip.sync(scene);
        }
    }

    /// Şarkıda başka yere gidildi.
    pub fn seek(&self, to: f64) {
        if let Some(clip) = &self.clip {
            let _ = clip.jump(to);
        }
    }

    pub fn status(&self) -> Status {
        match (&self.url, &self.clip) {
            (None, _) => Status::Empty,
            (Some(_), None) => Status::Failed,
            (Some(_), Some(clip)) => clip.feed.status(),
        }
    }

    /// Klibin saniyesi.
    #[cfg(test)]
    pub fn position(&self) -> f64 {
        let clip = self.clip.as_ref().expect("klip açık değil");
        seconds(clip.player.PlaybackSession().unwrap().Position().unwrap())
    }

    pub fn stop(&mut self) {
        (self.url, self.clip) = (None, None);
    }
}

impl Clip {
    fn open(window: HWND, agent: &ureq::Agent, video: &ResolvedVideo, start: f64) -> Result<Self> {
        let player = MediaPlayer::new()?;
        player.SetAutoPlay(false)?;
        player.SetIsMuted(true)?;
        // Klavyenin medya tuşları ve kilit ekranı şarkının; klip onlara karışmasın.
        player.CommandManager()?.SetIsEnabled(false)?;
        let stage = Stage::open(window, &player)?;

        let feed = Arc::new(Feed {
            agent: agent.clone(),
            user_agent: video.user_agent.clone(),
            gone: AtomicBool::new(false),
            status: AtomicU8::new(Status::Loading as u8),
            wanted: AtomicU64::new(start.to_bits()),
            source: Mutex::new(None),
        });
        // Önce sesin olduğu yere gidilir, sonra görünür; yoksa klibin başı bir an parlıyor.
        let heard = feed.clone();
        player.MediaOpened(&TypedEventHandler::new(move |player: windows::core::Ref<MediaPlayer>, _| {
            let at = f64::from_bits(heard.wanted.load(Ordering::Relaxed));
            player.as_ref().map_or(Ok(()), |player| player.PlaybackSession()?.SetPosition(span(at)))
        }))?;
        let heard = feed.clone();
        player.SeekCompleted(&TypedEventHandler::new(move |_, _| {
            heard.set(Status::Ready);
            Ok(())
        }))?;
        let heard = feed.clone();
        player.MediaFailed(&TypedEventHandler::new(move |_, _| {
            heard.set(Status::Failed);
            Ok(())
        }))?;
        let (opening, target, url) = (feed.clone(), player.clone(), video.url.clone());
        thread::spawn(move || {
            if opening.fill(&target, &url).is_none() && !opening.gone.load(Ordering::Relaxed) {
                opening.set(Status::Failed);
            }
        });
        Ok(Self {
            player,
            stage,
            feed,
            born: Instant::now(),
            jumped: Cell::new(None),
            rate: Cell::new(1.0),
            playing: Cell::new(false),
        })
    }

    /// Oynatıcı bazen açıldığını ya da yerine gittiğini haber vermiyor; sonsuza dek beklenmesin.
    fn watch(&self) -> Result<()> {
        let waited = self.born.elapsed();
        if self.feed.status() == Status::Loading && waited > PATIENCE {
            if seconds(self.player.PlaybackSession()?.NaturalDuration()?) > 0.0 {
                self.feed.set(Status::Ready);
            } else if waited > TOO_LONG {
                self.feed.set(Status::Failed);
            }
        }
        Ok(())
    }

    fn sync(&self, scene: &Scene) -> Result<()> {
        self.watch()?;
        let place = scene.place.filter(|_| self.feed.status() == Status::Ready);
        self.stage.show(&self.player, place, &scene.holes, scene.scale)?;
        let playing = scene.playing && place.is_some();
        if self.playing.replace(playing) != playing {
            if playing { self.player.Play()? } else { self.player.Pause()? };
        }
        if place.is_none() {
            self.feed.wanted.store(scene.audio.to_bits(), Ordering::Relaxed);
            return Ok(());
        }
        let session = self.player.PlaybackSession()?;
        // Ses klipten uzunsa son görüntüde kalsın.
        let wanted = scene.audio.min(seconds(session.NaturalDuration()?) - 0.2);
        let behind = wanted - seconds(session.Position()?);
        if behind.abs() > if playing { JUMP } else { DRIFT } {
            if self.jumped.get().is_none_or(|at| at.elapsed() > PATIENCE) {
                self.jump(wanted)?;
            }
            return Ok(());
        }
        self.jumped.set(None);
        let rate = catch_up(behind, scene.speed);
        if playing && (rate - self.rate.get()).abs() > 0.004 {
            session.SetPlaybackRate(rate)?;
            self.rate.set(rate);
        }
        Ok(())
    }

    fn jump(&self, to: f64) -> Result<()> {
        self.jumped.set(Some(Instant::now()));
        self.player.PlaybackSession()?.SetPosition(span(to))
    }
}

/// `behind` saniye geride (eksiyse ileride) kalan klibin hızı.
fn catch_up(behind: f64, speed: f64) -> f64 {
    let nudge = if behind.abs() > DRIFT { behind.clamp(-0.2, 0.2) } else { 0.0 };
    speed * (1.0 + nudge)
}

impl Drop for Clip {
    fn drop(&mut self) {
        self.feed.gone.store(true, Ordering::Relaxed);
        // Sıra önemli: önce görüntü ağacı, en son oynatıcı. Başka türlü 40-80 MB ekran kartı
        // belleği Tını kapanana kadar geri gelmiyor.
        self.stage.close();
        let source = self.feed.source.lock().unwrap().take();
        let (player, surface) = (self.player.clone(), self.stage.surface.clone());
        // Oynatıcının kapanması yarım saniyeyi bulabiliyor; arayüz onu beklemesin.
        thread::spawn(move || {
            let _ = player.Pause();
            let _ = player.SetSource(None::<&IMediaPlaybackSource>);
            if let Some(source) = source {
                let _ = source.Close();
            }
            let _ = surface.Close();
            let _ = player.Close();
        });
    }
}

impl Feed {
    fn set(&self, status: Status) {
        self.status.store(status as u8, Ordering::Relaxed);
    }

    fn status(&self) -> Status {
        [Status::Empty, Status::Loading, Status::Ready, Status::Failed]
            .into_iter()
            .find(|status| *status as u8 == self.status.load(Ordering::Relaxed))
            .unwrap_or(Status::Failed)
    }

    /// Klibin parça listesini indirip oynatıcıya verir. Parçaları oynatıcı gerektikçe istiyor.
    fn fill(self: &Arc<Self>, player: &MediaPlayer, url: &str) -> Option<()> {
        let list = self.piece(url, None)?;
        let source = open_list(&list, url).ok()?;
        let feed = self.clone();
        let asked = TypedEventHandler::new(
            move |_, asked: windows::core::Ref<AdaptiveMediaSourceDownloadRequestedEventArgs>| {
                asked.as_ref().map_or(Ok(()), |asked| feed.answer(asked))
            },
        );
        source.DownloadRequested(&asked).ok()?;
        *self.source.lock().unwrap() = Some(source.clone());
        if self.gone.load(Ordering::Relaxed) {
            return None;
        }
        let source = MediaSource::CreateFromAdaptiveMediaSource(&source).ok()?;
        let item = MediaPlaybackItem::Create(&source).ok()?;
        player.SetSource(&item).ok()
    }

    /// Oynatıcının istediği parçayı indirir. Olmazsa boş bırakıyoruz, kendisi deniyor.
    fn answer(self: &Arc<Self>, asked: &AdaptiveMediaSourceDownloadRequestedEventArgs) -> Result<()> {
        let (result, later) = (asked.Result()?, asked.GetDeferral()?);
        let url = asked.ResourceUri()?.AbsoluteUri()?.to_string();
        let number = |value: Result<windows::Foundation::IReference<u64>>| value.and_then(|v| v.Value()).ok();
        let start = number(asked.ResourceByteRangeOffset());
        let range = start.zip(number(asked.ResourceByteRangeLength())).map(|(at, len)| at..at + len);
        let feed = self.clone();
        thread::spawn(move || {
            if let Some(bytes) = feed.piece(&url, range)
                && let Ok(buffer) = buffer(&bytes)
            {
                let _ = result.SetBuffer(&buffer);
            }
            let _ = later.Complete();
        });
        Ok(())
    }

    fn piece(&self, url: &str, range: Option<Range<u64>>) -> Option<Vec<u8>> {
        if self.gone.load(Ordering::Relaxed) {
            return None;
        }
        let urls: Vec<_> = std::iter::once(url.to_owned()).chain(resolver::fallback_url(url)).collect();
        stream::piece(&self.agent, &urls, &self.user_agent, range).ok()
    }
}

fn open_list(list: &[u8], url: &str) -> Result<AdaptiveMediaSource> {
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream)?;
    writer.WriteBytes(list)?;
    writer.StoreAsync()?.join()?;
    writer.DetachStream()?;
    stream.Seek(0)?;
    let kind = HSTRING::from("application/vnd.apple.mpegurl");
    let address = Uri::CreateUri(&HSTRING::from(url))?;
    let opened = AdaptiveMediaSource::CreateFromStreamAsync(&stream, &address, &kind)?.join()?;
    if opened.Status()? != AdaptiveMediaSourceCreationStatus::Success {
        return Err(opened.ExtendedError()?.into());
    }
    opened.MediaSource()
}

fn buffer(bytes: &[u8]) -> Result<IBuffer> {
    let writer = DataWriter::new()?;
    writer.WriteBytes(bytes)?;
    writer.DetachBuffer()
}

fn span(seconds: f64) -> TimeSpan {
    TimeSpan { Duration: (seconds.max(0.0) * 1e7) as i64 }
}

fn seconds(span: TimeSpan) -> f64 {
    span.Duration as f64 / 1e7
}

/// Klibin göründüğü küçük pencere.
struct Stage {
    window: HWND,
    compositor: Compositor,
    /// Görüntü ağacının kökü; bırakılırsa görüntü gider.
    target: DesktopWindowTarget,
    surface: MediaPlayerSurface,
    picture: SpriteVisual,
    shape: CompositionRoundedRectangleGeometry,
    now: RefCell<Option<Place>>,
}

/// Pikselle; pencerenin o anki yeri, köşeleri ve üstündeki delikler.
#[derive(PartialEq)]
struct Place {
    at: [i32; 4],
    scale: f32,
    holes: Vec<[i32; 4]>,
}

impl Place {
    fn new(place: Rect, holes: &[Rect], scale: f32) -> Option<Self> {
        let pixels = |rect: Rect| {
            [rect.left(), rect.top(), rect.right(), rect.bottom()].map(|edge| (edge * scale).round() as i32)
        };
        let at = pixels(place);
        let over = holes.iter().filter(|hole| hole.intersects(place));
        let holes = over.map(|hole| pixels(hole.translate(-place.min.to_vec2()))).collect();
        let new = Self { at, scale, holes };
        new.size().iter().all(|side| *side > 2).then_some(new)
    }

    /// Boş bir yerin kenarları sonsuzda olabiliyor, çıkarma taşmasın.
    fn size(&self) -> [i32; 2] {
        [self.at[2].saturating_sub(self.at[0]), self.at[3].saturating_sub(self.at[1])]
    }
}

impl Stage {
    fn open(parent: HWND, player: &MediaPlayer) -> Result<Self> {
        let compositor = compositor()?;
        // SAFETY: sınıfın adı ve yordamı program boyunca yaşıyor; `parent` açık bir pencere.
        let window = unsafe {
            let program = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: program,
                lpszClassName: CLASS,
                ..WNDCLASSW::default()
            };
            RegisterClassW(&class); // ikinci klipte zaten kayıtlı
            let style = WS_EX_NOREDIRECTIONBITMAP;
            CreateWindowExW(style, CLASS, None, WS_CHILD, 0, 0, 1, 1, Some(parent), None, Some(program), None)?
        };
        let open = || {
            let interop: ICompositorDesktopInterop = compositor.cast()?;
            // SAFETY: pencereyi az önce bu thread'de açtık.
            let target = unsafe { interop.CreateDesktopWindowTarget(window, true)? };
            let surface = player.GetSurface(&compositor)?;
            let picture = compositor.CreateSpriteVisual()?;
            picture.SetBrush(&compositor.CreateSurfaceBrushWithSurface(&surface.CompositionSurface()?)?)?;
            let shape = compositor.CreateRoundedRectangleGeometry()?;
            picture.SetClip(&compositor.CreateGeometricClipWithGeometry(&shape)?)?;
            target.SetRoot(&picture)?;
            Ok(Self { window, compositor: compositor.clone(), target, surface, picture, shape, now: RefCell::new(None) })
        };
        // SAFETY: pencere bizim; kurulamadıysa boşta kalmasın.
        open().inspect_err(|_| unsafe { _ = DestroyWindow(window) })
    }

    fn show(&self, player: &MediaPlayer, place: Option<Rect>, holes: &[Rect], scale: f32) -> Result<()> {
        let new = place.and_then(|place| Place::new(place, holes, scale));
        let mut now = self.now.borrow_mut();
        if new == *now {
            return Ok(());
        }
        let old = std::mem::replace(&mut *now, new);
        let Some(new) = &*now else {
            // SAFETY: pencere bizim.
            unsafe { _ = ShowWindow(self.window, SW_HIDE) };
            return Ok(());
        };
        let [width, height] = new.size();
        if old.as_ref().is_none_or(|old| old.size() != new.size() || old.scale != scale) {
            let size = Vector2 { X: width as f32, Y: height as f32 };
            self.picture.SetSize(size)?;
            self.shape.SetSize(size)?;
            self.shape.SetCornerRadius(Vector2 { X: RADIUS * scale, Y: RADIUS * scale })?;
            player.SetSurfaceSize(Size { Width: size.X, Height: size.Y })?;
        }
        let cut_before = old.is_some_and(|old| !old.holes.is_empty());
        // SAFETY: pencere bizim. `SetWindowRgn` şekli üstüne alıyor, onu biz silmiyoruz.
        unsafe {
            if new.holes.is_empty() {
                if cut_before {
                    SetWindowRgn(self.window, None, true);
                }
            } else {
                let shape = CreateRectRgn(0, 0, width, height);
                let round = (HOLE_RADIUS * 2.0 * scale) as i32;
                for [left, top, right, bottom] in &new.holes {
                    let hole = CreateRoundRectRgn(*left, *top, right + 1, bottom + 1, round, round);
                    CombineRgn(Some(shape), Some(shape), Some(hole), RGN_DIFF);
                    _ = DeleteObject(hole.into());
                }
                SetWindowRgn(self.window, Some(shape), true);
            }
            let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW;
            SetWindowPos(self.window, None, new.at[0], new.at[1], width, height, flags)
        }
    }

    fn close(&self) {
        let _ = self.picture.SetBrush(None::<&CompositionBrush>);
        let _ = self.target.SetRoot(None::<&Visual>);
        let _ = self.target.Close();
        let _ = self.compositor.Close();
        // SAFETY: pencere bizim; asıl pencereyle birlikte kapandıysa yalnızca hata dönüyor.
        unsafe { _ = DestroyWindow(self.window) };
    }
}

fn compositor() -> Result<Compositor> {
    QUEUE.with(|kept| {
        if kept.get().is_none() {
            let options = DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_NONE,
            };
            // SAFETY: seçenekler çağrı boyunca yaşıyor; bu thread'de başka kuyruk yok.
            let _ = kept.set(unsafe { CreateDispatcherQueueController(options)? });
        }
        Compositor::new()
    })
}

/// Fareye "burada pencere yok" der; tıklama alttaki arayüze gider.
unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == WM_NCHITTEST {
        return LRESULT(HTTRANSPARENT as isize);
    }
    // SAFETY: Windows'un verdiği değerler olduğu gibi geri gidiyor.
    unsafe { DefWindowProcW(window, message, w, l) }
}

#[cfg(test)]
pub mod tests {
    use egui::{pos2, vec2};
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
    use windows::Win32::UI::WindowsAndMessaging::*;

    use super::*;

    #[test]
    fn a_late_clip_speeds_up_a_little() {
        assert_eq!(catch_up(0.01, 1.0), 1.0);
        assert!((catch_up(0.1, 1.0) - 1.1).abs() < 1e-9);
        assert!((catch_up(-0.5, 2.0) - 1.6).abs() < 1e-9, "hızlı çalarken de oranı aynı");
    }

    #[test]
    fn the_hole_is_measured_from_the_clip() {
        let clip = Rect::from_min_size(pos2(100.0, 50.0), vec2(320.0, 180.0));
        let list = Rect::from_min_size(pos2(80.0, 20.0), vec2(200.0, 100.0));
        let place = Place::new(clip, &[list], 1.5).unwrap();
        assert_eq!(place.at, [150, 75, 630, 345]);
        assert_eq!(place.holes, [[-30, -45, 270, 105]]);
        let far = list.translate(vec2(900.0, 0.0));
        assert!(Place::new(clip, &[far], 1.5).unwrap().holes.is_empty());
        assert!(Place::new(Rect::NOTHING, &[], 1.0).is_none());
    }

    /// Pencerenin ekrandaki hali, klip dahil.
    pub fn photo(window: HWND, file: &std::path::Path) -> image::RgbImage {
        // SAFETY: pencere bu thread'in; tampon resmin boyunda.
        unsafe {
            let mut area = windows::Win32::Foundation::RECT::default();
            GetClientRect(window, &mut area).unwrap();
            let screen = GetDC(Some(window));
            let (dc, bitmap) = (CreateCompatibleDC(Some(screen)), CreateCompatibleBitmap(screen, area.right, area.bottom));
            let old = SelectObject(dc, bitmap.into());
            // 1: yalnızca içi, 2: ekran kartının koyduğu görüntüyle birlikte.
            assert!(PrintWindow(window, dc, PRINT_WINDOW_FLAGS(3)).as_bool());
            SelectObject(dc, old);
            let header = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: area.right,
                biHeight: -area.bottom,
                biPlanes: 1,
                biBitCount: 32,
                ..BITMAPINFOHEADER::default()
            };
            let mut info = BITMAPINFO { bmiHeader: header, ..BITMAPINFO::default() };
            let mut pixels = vec![0u8; (area.right * area.bottom * 4) as usize];
            let rows = area.bottom as u32;
            GetDIBits(dc, bitmap, 0, rows, Some(pixels.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
            _ = DeleteObject(bitmap.into());
            _ = DeleteDC(dc);
            ReleaseDC(Some(window), screen);
            let pixels = pixels.chunks(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
            let image = image::RgbImage::from_raw(area.right as u32, rows, pixels).unwrap();
            image.save(file).unwrap();
            image
        }
    }

    /// Gerçek bir klip, uydurma bir ses saati: ayrılık, atlama ve üstündeki delik.
    #[test]
    #[ignore = "internet ister, kısa süre pencere açar"]
    fn a_clip_follows_the_sound() {
        let (client, video) = a_clip();
        let window = a_window();
        let folder = std::path::PathBuf::from(std::env::var_os("TINI_RESIM").expect("TINI_RESIM"));
        let mut player = VideoPlayer::default();
        player.load(window, &client.agent, &video, 20.0);
        let mut scene = a_scene();
        let clock = Instant::now();
        let mut play = |seconds: f64, ahead: f64, holes: &[Rect], speed: f64| {
            let start = clock.elapsed().as_secs_f64();
            scene.holes = holes.to_vec();
            scene.speed = speed;
            let mut passed = 0.0;
            while passed < seconds {
                listen();
                passed = clock.elapsed().as_secs_f64() - start;
                scene.audio = ahead + passed * speed;
                player.sync(&scene);
            }
            let apart = player.position() - scene.audio;
            println!("{:.1}. saniye, {speed} hız: sesten {apart:+.3} sn", scene.audio);
            assert!(player.status() == Status::Ready && apart.abs() < 0.1);
        };
        play(7.0, 20.0, &[], 1.0);
        let list = Rect::from_min_size(pos2(200.0, 0.0), vec2(300.0, 200.0));
        play(1.0, 27.0, &[list], 1.0);
        let image = photo(window, &folder.join("klip-delik.png"));
        assert_eq!(image.get_pixel(300, 100).0, [255; 3], "liste klibin altında kaldı");
        play(5.0, 90.0, &[], 1.0);
        play(4.0, 95.0, &[], 1.5);
        // SAFETY: pencere bizim.
        unsafe { DestroyWindow(window).unwrap() };
    }

    /// Programın kendine ayırdığı bellek, MB.
    pub fn memory() -> f64 {
        let ask = format!("(Get-Process -Id {}).PrivateMemorySize64", std::process::id());
        let mut shell = std::process::Command::new("powershell");
        let answer = crate::repair::quiet(shell.args(["-NoProfile", "-Command", &ask])).output().unwrap();
        String::from_utf8_lossy(&answer.stdout).trim().parse::<f64>().unwrap() / f64::from(1 << 20)
    }

    /// Ortadan açılan klip doğru yerden başlamalı, kapanan klip belleği geri vermeli.
    #[test]
    #[ignore = "internet ister, kısa süre pencere açar"]
    fn closing_gives_the_memory_back() {
        let (client, video) = a_clip();
        let window = a_window();
        let before = memory();
        let mut lefts = Vec::new();
        let mut player = VideoPlayer::default();
        for from in [20.0, 150.0, 60.0, 200.0, 90.0] {
            player.load(window, &client.agent, &video, from);
            let clock = Instant::now();
            let mut scene = a_scene();
            while clock.elapsed() < Duration::from_secs(5) {
                listen();
                scene.audio = from + clock.elapsed().as_secs_f64();
                player.sync(&scene);
            }
            let (apart, open) = (player.position() - scene.audio, memory() - before);
            player.stop();
            let clock = Instant::now();
            while clock.elapsed() < Duration::from_secs(3) {
                listen();
            }
            let left = memory() - before;
            println!("{from}: sesten {apart:+.2} sn, açıkken +{open:.0} MB, kapanınca +{left:.0} MB");
            assert!(apart.abs() < 1.0);
            lefts.push(left);
        }
        assert!(lefts[lefts.len() - 1] < lefts[0] + 10.0, "her açılışta biraz daha büyüyor");
        // SAFETY: pencere bizim.
        unsafe { DestroyWindow(window).unwrap() };
    }

    fn a_clip() -> (crate::api::Client, ResolvedVideo) {
        let login = Arc::new(crate::login::Keeper::new(None));
        let client = crate::api::Client::new(crate::http_agent(), login, true);
        let feed = client.search("Kenan Doğulu Ara Beni Lütfen", crate::api::Kind::Songs).unwrap();
        let song = super::super::video_candidates(&feed).into_iter().next().unwrap();
        let video = super::super::resolve(&client, &song).unwrap();
        (client, video)
    }

    /// En arkada, odağı almadan açılan bir pencere.
    fn a_window() -> HWND {
        let (style, more) = (WS_OVERLAPPEDWINDOW, WINDOW_EX_STYLE::default());
        // SAFETY: hazır sınıf; pencere bu thread'de açılıp burada kapanıyor.
        unsafe {
            let name = w!("klip denemesi");
            let window = CreateWindowExW(more, w!("STATIC"), name, style, 60, 60, 900, 620, None, None, None, None);
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
            SetWindowPos(window.clone().unwrap(), Some(HWND_BOTTOM), 0, 0, 0, 0, flags).unwrap();
            window.unwrap()
        }
    }

    fn a_scene() -> Scene {
        let place = Rect::from_min_size(pos2(40.0, 30.0), vec2(800.0, 450.0));
        Scene { place: Some(place), holes: Vec::new(), scale: 1.0, playing: true, audio: 0.0, speed: 1.0 }
    }

    /// Bu thread'e gelen mesajları dağıtır, biraz bekler.
    fn listen() {
        // SAFETY: `message` çağrılar boyunca yaşıyor.
        unsafe {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
}
