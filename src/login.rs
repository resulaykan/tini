//! Google girişi: giriş penceresi ve oturumu canlı tutan `Keeper`.
//!
//! WebView2 (Edge'in motoru) yüzlerce MB bellek kullanır, o yüzden ana uygulamada değil
//! ayrı bir süreçte açıyoruz: uygulama kendini `--giris` ile bir kez daha başlatır, giriş
//! bitince o süreç kapanır ve bütün belleği geri verir.
//!
//! Şifre doğrudan Google'ın sayfasına yazılır, bu kod onu hiç görmez. Biz yalnızca giriş
//! bittikten sonra oluşan YouTube çerezlerini alırız.
//!
//! YouTube bu çerezleri kısa ömürlü veriyor (~2 saat) ve gerçek tarayıcıda sayfanın
//! kendisi yeniliyor. Biz de öyle yapıyoruz: giriş penceresinin profili saklanıyor, süre
//! dolunca aynı pencere görünmeden (`--yenile`) birkaç saniyeliğine açılıyor, Google
//! hesabı tanıyıp yeni çerez veriyor. Tanımazsa kullanıcının yeniden girmesi gerekiyor.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use winit::application::ApplicationHandler;
#[cfg(target_os = "macos")]
use winit::dpi::LogicalPosition;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowId};
use wry::{PageLoadEvent, WebContext, WebView, WebViewBuilder};

use crate::session::{self, ORIGIN, Session};

pub const FLAG: &str = "--giris";
pub const QUIET_FLAG: &str = "--yenile";

/// YouTube Music'teki "Oturum aç" düğmesinin gittiği adres. Hesap zaten açıksa hiçbir
/// şey sormadan geri döner.
const START: &str = "https://accounts.google.com/ServiceLogin?ltmpl=music&service=youtube&hl=tr\
    &passive=true&continue=https%3A%2F%2Fwww.youtube.com%2Fsignin%3Faction_handle_signin%3Dtrue\
    %26app%3Ddesktop%26hl%3Dtr%26next%3Dhttps%253A%252F%252Fmusic.youtube.com%252F";

#[cfg(target_os = "macos")]
const START_INTERACTIVE: &str = "https://accounts.google.com/ServiceLogin?ltmpl=music&service=youtube&hl=tr\
    &continue=https%3A%2F%2Fwww.youtube.com%2Fsignin%3Faction_handle_signin%3Dtrue\
    %26app%3Ddesktop%26hl%3Dtr%26next%3Dhttps%253A%252F%252Fmusic.youtube.com%252F";

#[cfg(target_os = "macos")]
const SAFARI_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.3 Safari/605.1.15";

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn tini_macos_add_edit_menu();
}

/// Sessiz yenileme bundan uzun sürerse vazgeçilir…
const PATIENCE: Duration = Duration::from_secs(25);
/// …ya da Google'ın bir sayfasında bu kadar takılırsa: demek ki kullanıcıya bir şey soruyor.
const STUCK: Duration = Duration::from_secs(4);

const CANCELLED: u8 = 1;
const FAILED: u8 = 2;

/// Bütün isteklerin paylaştığı oturum. Süresi dolduğunda arkada bir kez yenilenir;
/// o sırada gelen öbür istekler bekleyip yenisini kullanır.
pub struct Keeper {
    current: Mutex<Option<Arc<Session>>>,
    renewing: Mutex<()>,
}

impl Keeper {
    pub fn new(session: Option<Session>) -> Self {
        Self { current: Mutex::new(session.map(Arc::new)), renewing: Mutex::new(()) }
    }

    pub fn current(&self) -> Option<Arc<Session>> {
        self.current.lock().unwrap().clone()
    }

    pub fn set(&self, session: Option<Session>) {
        *self.current.lock().unwrap() = session.map(Arc::new);
    }

    /// `old` artık geçmiyor. Birkaç saniye sürebilir; arayüz thread'inden çağırma.
    pub fn renew(&self, old: &Arc<Session>) -> Option<Arc<Session>> {
        self.renew_with(old, || {
            #[cfg(target_os = "macos")]
            if old.is_from_brave() {
                return crate::brave::renew();
            }
            open(QUIET_FLAG).ok()
        })
    }

    fn renew_with(
        &self,
        old: &Arc<Session>,
        ask: impl FnOnce() -> Option<Session>,
    ) -> Option<Arc<Session>> {
        let _one_at_a_time = self.renewing.lock().unwrap();
        let now = self.current()?;
        if !Arc::ptr_eq(&now, old) {
            return Some(now); // biz beklerken başkası yeniledi
        }
        let fresh = ask().map(Arc::new);
        let mut current = self.current.lock().unwrap();
        // Bu arada kullanıcı çıkış yapmış olabilir; oturumu geri getirme.
        if current.as_ref().is_some_and(|now| Arc::ptr_eq(now, old)) {
            current.clone_from(&fresh);
        }
        current.clone()
    }
}

/// Ana uygulamadan çağrılır; pencere kapanana kadar bekler, arayüz thread'inden çağırma.
pub fn open_window() -> Result<Session, String> {
    open(FLAG)
}

fn open(flag: &str) -> Result<Session, String> {
    let status = std::env::current_exe()
        .and_then(|exe| Command::new(exe).arg(flag).arg(profile()).status())
        .map_err(|e| format!("Giriş penceresi açılamadı: {e}"));
    match status?.code() {
        Some(0) => Session::load().ok_or_else(|| "Kaydedilen oturum okunamadı".into()),
        Some(code) if code == i32::from(CANCELLED) => Err("Giriş tamamlanmadı.".into()),
        #[cfg(windows)]
        _ => Err("Giriş penceresi çalışmadı. WebView2 kurulu mu?".into()),
        #[cfg(not(windows))]
        _ => Err("Giriş penceresi açılamadı.".into()),
    }
}

/// Oturumu ve giriş penceresinin profilini bu bilgisayardan siler.
pub fn forget() -> io::Result<()> {
    Session::delete()?;
    let folder = profile();
    thread::spawn(move || remove(&folder));
    Ok(())
}

/// Giriş penceresinin profili; WebView2 içindeki çerezleri Windows hesabıyla şifreliyor.
fn profile() -> PathBuf {
    session::data_dir().join("giris")
}

/// WebView2'nin kendi süreçleri biraz geç kapanıyor, dosyaları hemen bırakmıyor.
fn remove(folder: &Path) {
    for _ in 0..10 {
        if !folder.exists() || std::fs::remove_dir_all(folder).is_ok() {
            return;
        }
        thread::sleep(Duration::from_millis(300));
    }
}

/// `--giris` ya da `--yenile` ile açılan süreçte çalışır.
pub fn run(profile: PathBuf, quiet: bool) -> ExitCode {
    let Ok(event_loop) = EventLoop::with_user_event().build() else {
        return ExitCode::from(FAILED);
    };
    let proxy = event_loop.create_proxy();
    if quiet {
        remind(&proxy, PATIENCE, None);
    }
    let context = WebContext::new(Some(profile));
    let mut login = Login {
        webview: None,
        window: None,
        context,
        proxy,
        quiet,
        steps: 0,
        exit_code: CANCELLED,
    };
    if event_loop.run_app(&mut login).is_err() {
        login.exit_code = FAILED;
    }
    ExitCode::from(login.exit_code)
}

enum Signal {
    Page { url: String, finished: bool },
    /// Bu adımdan beri ilerleme yoksa vazgeç; `None` ise her durumda.
    GiveUp(Option<u32>),
}

fn remind(proxy: &EventLoopProxy<Signal>, after: Duration, step: Option<u32>) {
    let proxy = proxy.clone();
    thread::spawn(move || {
        thread::sleep(after);
        let _ = proxy.send_event(Signal::GiveUp(step));
    });
}

struct Login {
    // Alanlar yazıldıkları sırayla düşer; webview pencereden önce kapanmalı.
    webview: Option<WebView>,
    window: Option<Window>,
    context: WebContext,
    proxy: EventLoopProxy<Signal>,
    /// Pencere gösterilmeden, kullanıcıya bir şey sorulmadan yenileniyor.
    quiet: bool,
    /// Şimdiye kadar başlayan ve biten sayfa sayısı.
    steps: u32,
    exit_code: u8,
}

impl Login {
    fn open(&mut self, event_loop: &ActiveEventLoop) -> Result<(), String> {
        let attributes = Window::default_attributes()
            .with_title("Google ile giriş")
            .with_inner_size(LogicalSize::new(520.0, 720.0))
            .with_visible(!self.quiet)
            .with_active(!self.quiet);
        let window = event_loop.create_window(attributes).map_err(|e| e.to_string())?;
        let proxy = self.proxy.clone();
        #[cfg(target_os = "macos")]
        let start_url = if self.quiet { START } else { START_INTERACTIVE };
        #[cfg(not(target_os = "macos"))]
        let start_url = START;

        let builder = WebViewBuilder::new_with_web_context(&mut self.context)
            .with_url(start_url)
            .with_focused(!self.quiet)
            .with_on_page_load_handler(move |event, url| {
                let finished = matches!(event, PageLoadEvent::Finished);
                let _ = proxy.send_event(Signal::Page { url, finished });
            });
        #[cfg(target_os = "macos")]
        let builder = builder.with_user_agent(SAFARI_UA);
        // macOS'ta `build` pencerenin içeriğini kendi görünümüyle değiştiriyor. winit orada hâlâ
        // kendi görünümünü sandığı için, pencere odağı kaybettiği anda süreç çöküyordu.
        #[cfg(target_os = "macos")]
        let webview = builder.build_as_child(&window);
        #[cfg(not(target_os = "macos"))]
        let webview = builder.build(&window);
        let webview = webview.map_err(|e| e.to_string())?;
        #[cfg(target_os = "macos")]
        if !self.quiet {
            let _ = webview.focus(); // klavye doğrudan sayfaya yazsın
            // SAFETY: olay döngüsünün içindeyiz, yani ana thread'deyiz; menü yalnızca oradan değişir.
            unsafe { tini_macos_add_edit_menu() };
        }
        self.webview = Some(webview);
        self.window = Some(window);
        Ok(())
    }

    fn take_session(&self) -> Option<Result<(), String>> {
        let webview = self.webview.as_ref()?;
        let cookies = webview.cookies_for_url(ORIGIN).ok().unwrap_or_default();
        if let Some(session) = Session::from_cookies(&cookies) {
            return Some(session.save());
        }
        #[cfg(target_os = "macos")]
        if let Ok(all) = webview.cookies() {
            let yt: Vec<_> = all
                .into_iter()
                .filter(|c| c.domain().is_some_and(|d| d.ends_with("youtube.com")))
                .collect();
            if let Some(session) = Session::from_cookies(&yt) {
                return Some(session.save());
            }
        }
        None
    }
}

impl ApplicationHandler<Signal> for Login {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() && self.open(event_loop).is_err() {
            self.exit_code = FAILED;
            event_loop.exit();
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, signal: Signal) {
        let (url, finished) = match signal {
            Signal::Page { url, finished } => (url, finished),
            Signal::GiveUp(step) => {
                if step.is_none_or(|step| step == self.steps) {
                    event_loop.exit();
                }
                return;
            }
        };
        self.steps += 1;
        // Adres çubuğu yok; şifreyi nereye yazdığını başlıkta görebil.
        let host = url.split('/').nth(2).unwrap_or_default();
        if let Some(window) = &self.window
            && !host.is_empty()
        {
            window.set_title(&format!("Google ile giriş · {host}"));
        }
        if finished && url.starts_with(ORIGIN) {
            match self.take_session() {
                Some(Ok(())) => self.exit_code = 0,
                Some(Err(_)) => self.exit_code = FAILED,
                None => return, // henüz giriş yapılmamış
            }
            event_loop.exit();
        } else if finished && self.quiet {
            remind(&self.proxy, STUCK, Some(self.steps));
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            // Alt görünüm pencereyle birlikte kendiliğinden büyümüyor.
            #[cfg(target_os = "macos")]
            WindowEvent::Resized(size) => {
                if let Some(webview) = &self.webview {
                    let position = LogicalPosition::new(0.0, 0.0).into();
                    let _ = webview.set_bounds(wry::Rect { position, size: size.into() });
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_requests_share_one_renewal() {
        let keeper = Keeper::new(Some(Session::sample("eski")));
        let old = keeper.current().unwrap();
        let asked = Mutex::new(0);
        thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    let fresh = keeper.renew_with(&old, || {
                        *asked.lock().unwrap() += 1;
                        thread::sleep(Duration::from_millis(30));
                        Some(Session::sample("yeni"))
                    });
                    assert!(!Arc::ptr_eq(&fresh.unwrap(), &old));
                });
            }
        });
        assert_eq!(*asked.lock().unwrap(), 1);
    }

    #[test]
    fn signing_out_wins_over_renewal() {
        let keeper = Keeper::new(Some(Session::sample("eski")));
        let old = keeper.current().unwrap();
        let fresh = keeper.renew_with(&old, || {
            keeper.set(None); // yenilenirken "Çıkış yap"a basıldı
            Some(Session::sample("yeni"))
        });
        assert!(fresh.is_none() && keeper.current().is_none());

        // Yenilenemeyen oturum da bırakılır ki her istek yeniden denemesin.
        keeper.set(Some(Session::sample("eski")));
        let old = keeper.current().unwrap();
        assert!(keeper.renew_with(&old, || None).is_none());
        assert!(keeper.current().is_none());
    }
}
