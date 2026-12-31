//! Menü çubuğu / sistem tepsisi simgesi ve tek kopya denetimi.

#[cfg(windows)]
mod windows_impl {

    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};

    use egui::{TextureHandle, TextureOptions};
    use windows::Win32::Foundation::{
        CloseHandle, HWND, LPARAM, LRESULT, POINT, WAIT_OBJECT_0, WPARAM,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
    };
    use windows::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
        Shell_NotifyIconW,
    };
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::{HSTRING, PCWSTR, Result, w};

    use crate::api::Track;
    use crate::app::Phase;
    use crate::covers::{self, Picture};
    use crate::flyout::{self, Flyout};
    use crate::session;
    use crate::theme::{self, Colors};
    use crate::ui::tray as inside;

    /// Simgeden gelen istekler.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Press {
        Open,
        Toggle,
        Next,
        Previous,
        Quit,
    }

    const CLASS: PCWSTR = w!("TiniTepsi");
    /// Simgenin üstünde fareyle bir şey yapıldı.
    const MOUSE: u32 = WM_APP;
    /// Şarkı ya da görünürlük değişti.
    const REFRESH: u32 = WM_APP + 1;
    /// Uygulama ikinci kez çalıştırıldı.
    const WAKE: u32 = WM_APP + 2;

    /// Menüdeki kapak indi.
    const COVER: u32 = WM_APP + 3;
    /// Yerine yeni sürüm geçecek, kapan.
    const QUIT: u32 = WM_APP + 4;

    #[derive(Clone, Debug, Hash, PartialEq)]
    pub struct Song {
        pub title: String,
        pub artist: String,
        pub thumb: Option<String>,
    }

    /// Menüde görünenler.
    #[derive(Clone, PartialEq)]
    pub struct Now {
        pub song: Option<Song>,
        pub phase: Phase,
        pub has_next: bool,
        pub colors: Colors,
        /// Kapağın rengi menüye vursun mu?
        pub glow: bool,
    }

    struct Shared {
        shown: bool,
        now: Now,
    }

    pub struct Tray {
        /// `HWND` thread'ler arasında taşınamıyor, ama yalnızca mesaj atıyoruz; sayısı yeter.
        window: isize,
        shared: Arc<Mutex<Shared>>,
        thread: Option<JoinHandle<()>>,
    }

    impl Tray {
        /// `on_press` simgenin thread'inden çağrılır.
        pub fn start(
            shown: bool,
            agent: ureq::Agent,
            on_press: impl Fn(Press) + Send + 'static,
        ) -> Result<Self> {
            let now = Now {
                song: None,
                phase: Phase::Idle,
                has_next: false,
                colors: theme::colors(),
                glow: false,
            };
            let shared = Arc::new(Mutex::new(Shared { shown, now }));
            let (tx, rx) = mpsc::channel();
            let for_thread = shared.clone();
            let thread = thread::spawn(move || {
                let window = open(for_thread, Box::new(on_press));
                let _ = tx.send(window.as_ref().map(|window| window.0 as isize).map_err(Clone::clone));
                if let Ok(window) = window {
                    listen(window, agent);
                }
            });
            let window = rx.recv().unwrap_or_else(|_| Err(windows::core::Error::empty()))?;
            Ok(Self { window, shared, thread: Some(thread) })
        }

        pub fn set_shown(&self, shown: bool) {
            self.shared.lock().unwrap().shown = shown;
            post(self.window, REFRESH);
        }

        /// Her karede çağrılabilir; bir şey değişmediyse kimseyi uyandırmaz.
        pub fn follow(&self, track: Option<&Track>, phase: &Phase, has_next: bool, glow: bool) {
            let colors = theme::colors();
            {
                let now = &mut self.shared.lock().unwrap().now;
                let same = match (&now.song, track) {
                    (Some(song), Some(track)) => {
                        song.title == track.title && song.artist == track.artist && song.thumb == track.thumb
                    }
                    (None, None) => true,
                    _ => false,
                };
                let rest = (now.has_next, now.colors, now.glow) == (has_next, colors, glow);
                if same && rest && now.phase == *phase {
                    return;
                }
                let song = track.map(|track| Song {
                    title: track.title.clone(),
                    artist: track.artist.clone(),
                    thumb: track.thumb.clone(),
                });
                *now = Now { song, phase: phase.clone(), has_next, colors, glow };
            }
            post(self.window, REFRESH);
        }
    }

    fn post(window: isize, message: u32) {
        let window = HWND(window as *mut _);
        // SAFETY: pencere `Tray` düşene kadar açık; kapanmış olsa bile çağrı yalnızca hata döner.
        let _ = unsafe { PostMessageW(Some(window), message, WPARAM(0), LPARAM(0)) };
    }

    impl Drop for Tray {
        /// Simge silinmeden kapanırsak üstüne gelinene kadar saatin yanında hayaleti kalıyor.
        fn drop(&mut self) {
            post(self.window, WM_CLOSE);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    /// Uygulama zaten açık mı?
    pub fn is_running() -> bool {
        // SAFETY: yalnızca pencerelere bakıyor.
        unsafe { FindWindowW(CLASS, &name()) }.is_ok()
    }

    /// Uygulama zaten açıksa onu öne çağırır.
    pub fn wake_running() -> bool {
        // SAFETY: bulunan pencere arada kapanırsa çağrılar yalnızca hata döner.
        unsafe {
            let Ok(window) = FindWindowW(CLASS, &name()) else { return false };
            let mut process = 0;
            GetWindowThreadProcessId(window, Some(&mut process));
            // Öne geçme hakkı şu an bizde (kullanıcı bizi az önce açtı); ötekine devrediyoruz.
            let _ = AllowSetForegroundWindow(process);
            PostMessageW(Some(window), WAKE, WPARAM(0), LPARAM(0)).is_ok()
        }
    }

    /// Açık kopyayı kapatır; yerine yenisi geçecek. 0.3.0'dan eskileri ricayı anlamıyor, onlar
    /// sonlandırılıyor (sıra ve kalınan yer birkaç saniyede bir zaten yazılıyor).
    pub fn close_running() {
        // SAFETY: süreç tutamacı aşağıda kapatılıyor; pencere arada kapanırsa çağrılar yalnızca
        // hata döner.
        unsafe {
            let Ok(window) = FindWindowW(CLASS, &name()) else { return };
            let mut id = 0;
            GetWindowThreadProcessId(window, Some(&mut id));
            let Ok(process) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, id) else { return };
            let _ = PostMessageW(Some(window), QUIT, WPARAM(0), LPARAM(0));
            if WaitForSingleObject(process, 3000) != WAIT_OBJECT_0 {
                // Simgesi saatin yanında hayalet gibi kalmasın.
                let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
                WaitForSingleObject(process, 500);
                let _ = TerminateProcess(process, 0);
                WaitForSingleObject(process, 2000);
            }
            let _ = CloseHandle(process);
        }
    }

    /// Her veri klasörünün ayrı penceresi var; denemeler kullanıcının uygulamasına karışmasın.
    fn name() -> HSTRING {
        HSTRING::from(session::data_dir().as_os_str())
    }

    struct State {
        shared: Arc<Mutex<Shared>>,
        on_press: Box<dyn Fn(Press)>,
        icon: HICON,
        /// Sağ tıklandı; menü burada açılacak.
        wanted: Cell<Option<POINT>>,
        /// Açık menü yeniden çizilmeli.
        changed: Cell<bool>,
        /// Görev çubuğu çöküp yeniden açılınca gelen mesaj; simge baştan eklenmeli.
        taskbar_created: u32,
        added: Cell<bool>,
    }

    thread_local! {
        static STATE: RefCell<Option<Rc<State>>> = const { RefCell::new(None) };
    }

    fn state() -> Option<Rc<State>> {
        STATE.with_borrow(|state| state.clone())
    }

    fn open(shared: Arc<Mutex<Shared>>, on_press: Box<dyn Fn(Press)>) -> Result<HWND> {
        // SAFETY: gösterilen bütün yazılar ve yapılar çağrılar bitene kadar yaşıyor; pencere
        // yordamı bu thread'de çalışıyor ve durumu bu thread'e özel `STATE`ten okuyor.
        unsafe {
            let program = GetModuleHandleW(None)?;
            let class = WNDCLASSW {
                lpfnWndProc: Some(receive),
                hInstance: program.into(),
                lpszClassName: CLASS,
                ..WNDCLASSW::default()
            };
            RegisterClassW(&class); // ikinci kez kaydedilirse hata veriyor, sorun değil
            let size = GetSystemMetrics(SM_CXSMICON).max(16) as u32;
            let state = State {
                shared,
                on_press,
                icon: icon(size)?,
                wanted: Default::default(),
                changed: Default::default(),
                taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
                added: Default::default(),
            };
            STATE.set(Some(Rc::new(state)));
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                CLASS,
                &name(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(program.into()),
                None,
            )?;
            refresh(window);
            Ok(window)
        }
    }

    fn listen(window: HWND, agent: ureq::Agent) {
        let (arrived, arrivals) = mpsc::channel();
        let mut menu = Menu { window, agent, arrived, arrivals, open: None, asked: None, cover: None };
        let mut message = MSG::default();
        // SAFETY: `message` döngü boyunca yaşıyor. Hata -1 döner, onda da çık.
        unsafe {
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                DispatchMessageW(&message);
                menu.follow();
            }
        }
    }

    /// Bir kapağın adresi ve kenarının piksel uzunluğu.
    type Wanted = (String, u32);

    /// Sağ tık menüsü. Pencere yordamları yalnızca not alır, iş her mesajdan sonra burada yapılır.
    struct Menu {
        window: HWND,
        agent: ureq::Agent,
        arrived: Sender<(Wanted, Picture)>,
        arrivals: Receiver<(Wanted, Picture)>,
        /// Açık menü ve kapağının onun egui'sine yüklenmiş hâli.
        open: Option<(Flyout, Option<TextureHandle>)>,
        /// En son istenen kapak; inemezse aynı menüde bir daha denenmez.
        asked: Option<Wanted>,
        /// En son inen kapak. Menü kapanınca da durur, aynı şarkıda beklemeden görünür.
        cover: Option<(Wanted, Picture)>,
    }

    impl Menu {
        fn follow(&mut self) {
            let Some(state) = state() else {
                self.open = None;
                return;
            };
            if let Some(at) = state.wanted.take() {
                self.open = None; // eskisi yenisinden önce kapansın
                self.asked = None;
                self.open = Flyout::open(self.window, at).ok().map(|flyout| (flyout, None));
                state.changed.set(true);
            }
            let Some((flyout, texture)) = &mut self.open else { return };
            if !state.changed.take() && !flyout.heard_something() {
                return;
            }

            let now = state.shared.lock().unwrap().now.clone();
            theme::adopt(now.colors);
            if let Some(cover) = self.arrivals.try_iter().last() {
                (self.cover, *texture) = (Some(cover), None);
            }
            let pixels = (inside::COVER * flyout.scale()).round() as u32;
            let thumb = now.song.as_ref().and_then(|song| song.thumb.clone());
            let wanted = thumb.map(|url| (url, pixels));
            let cover = self.cover.as_ref().filter(|(is, _)| Some(is) == wanted.as_ref());
            if let Some(wanted) = wanted.filter(|_| cover.is_none())
                && self.asked.as_ref() != Some(&wanted)
            {
                self.asked = Some(wanted.clone());
                let (agent, arrived, window) = (self.agent.clone(), self.arrived.clone(), self.window.0 as isize);
                thread::spawn(move || {
                    if let Some(picture) = covers::fetch(&agent, wanted.0.clone(), wanted.1) {
                        let _ = arrived.send((wanted, picture));
                        post(window, COVER);
                    }
                });
            }
            let cover = cover.map(|(_, picture)| {
                let load = || flyout.ctx().load_texture("cover", picture.image.clone(), TextureOptions::LINEAR);
                (&*texture.get_or_insert_with(load), picture.tint)
            });

            let pressed = flyout.frame(inside::size(&now), |ui| inside::draw(ui, &now, cover));
            let Some(pressed) = pressed else {
                self.open = None;
                return;
            };
            let Some(press) = pressed else { return };
            if press == Press::Open {
                // Menü kapanınca başka bir uygulama öne geçerse asıl pencereyi öne alamayız;
                // o açılana kadar önde görünmez penceremiz dursun.
                // SAFETY: kendi penceremiz.
                let _ = unsafe { SetForegroundWindow(self.window) };
            }
            (state.on_press)(press);
            if matches!(press, Press::Open | Press::Quit) {
                self.open = None;
            }
        }
    }

    fn icon(size: u32) -> Result<HICON> {
        let mut pixels = crate::mark::icon_pixels(size);
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2); // Windows mavi, yeşil, kırmızı sırasını istiyor
        }
        // Saydamlık piksellerin içinde; eski usul siyah-beyaz maskeye gerek yok ama yeri dolmalı.
        let mask = vec![0u8; (size.div_ceil(16) * 2 * size) as usize];
        // SAFETY: iki dizi de istenen boyda; Windows onları kopyalıyor.
        unsafe {
            CreateIcon(None, size as i32, size as i32, 1, 32, mask.as_ptr(), pixels.as_ptr())
        }
    }

    extern "system" fn receive(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        // Yordam iç içe çağrılabiliyor; `STATE`i ödünçte tutmayıp kopyasını alıyoruz.
        let Some(state) = state() else {
            // SAFETY: bize gelen değerleri olduğu gibi Windows'a geri veriyoruz.
            return unsafe { DefWindowProcW(window, message, w, l) };
        };
        match message {
            MOUSE => match l.0 as u32 {
                WM_LBUTTONUP => (state.on_press)(Press::Open),
                WM_RBUTTONUP => {
                    let mut at = POINT::default();
                    // SAFETY: `at` çağrı bitene kadar yaşıyor.
                    let _ = unsafe { GetCursorPos(&mut at) };
                    state.wanted.set(Some(at));
                    flyout::nudge(window);
                }
                _ => {}
            },
            WAKE => (state.on_press)(Press::Open),
            QUIT => (state.on_press)(Press::Quit),
            REFRESH => {
                refresh(window);
                state.changed.set(true);
            }
            COVER => state.changed.set(true),
            WM_DESTROY => {
                let _ = notify(window, &state, NIM_DELETE);
                STATE.set(None);
                // SAFETY: simge artık hiçbir yerde kullanılmıyor.
                unsafe {
                    let _ = DestroyIcon(state.icon);
                    PostQuitMessage(0);
                }
            }
            _ if message == state.taskbar_created => {
                state.added.set(false);
                refresh(window);
            }
            // SAFETY: yukarıdaki gibi. WM_CLOSE burada pencereyi yok edip WM_DESTROY gönderir.
            _ => return unsafe { DefWindowProcW(window, message, w, l) },
        }
        LRESULT(0)
    }

    /// Simgeyi istenen duruma getirir: ekler, yazısını günceller ya da kaldırır.
    fn refresh(window: HWND) {
        let Some(state) = state() else { return };
        let shown = state.shared.lock().unwrap().shown;
        match (shown, state.added.get()) {
            (true, false) => state.added.set(notify(window, &state, NIM_ADD)),
            (true, true) => _ = notify(window, &state, NIM_MODIFY),
            (false, true) => state.added.set(!notify(window, &state, NIM_DELETE)),
            (false, false) => {}
        }
    }

    fn notify(window: HWND, state: &State, what: windows::Win32::UI::Shell::NOTIFY_ICON_MESSAGE) -> bool {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: MOUSE,
            hIcon: state.icon,
            ..NOTIFYICONDATAW::default()
        };
        let song = state.shared.lock().unwrap().now.song.clone();
        let tip = song.map_or("Tını".into(), |song| shorten(&format!("{} – {}", song.title, song.artist), 120));
        for (slot, unit) in data.szTip.iter_mut().zip(tip.encode_utf16()) {
            *slot = unit;
        }
        // SAFETY: `data` çağrı bitene kadar yaşıyor ve boyu doğru yazıldı.
        unsafe { Shell_NotifyIconW(what, &data).as_bool() }
    }

    fn shorten(text: &str, longest: usize) -> String {
        if text.encode_utf16().count() <= longest {
            return text.to_owned();
        }
        let mut left = longest - 1;
        let fits = |c: &char| {
            let room = left >= c.len_utf16();
            left = left.saturating_sub(c.len_utf16());
            room
        };
        text.chars().take_while(fits).chain(['…']).collect()
    }

    #[cfg(test)]
    mod tests {
        use std::time::Duration;

        use windows::Win32::UI::Shell::{NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect};

        use super::*;

        #[test]
        fn long_names_are_cut() {
            assert_eq!(shorten("Duman – Oje", 20), "Duman – Oje");
            assert_eq!(shorten("abcdef", 4), "abc…");
            assert_eq!(shorten("ab😀😀", 5), "ab😀…");
        }

        /// Simge gerçekten görev çubuğunda mı, istekler geliyor mu, kapanınca siliniyor mu?
        #[test]
        #[ignore = "saatin yanına birkaç saniyelik simge koyar"]
        fn lives_next_to_the_clock() {
            let (tx, rx) = mpsc::channel();
            let send = move |press| tx.send(press).unwrap();
            let tray = Tray::start(true, crate::http_agent(), send).unwrap();
            let window = tray.window;
            let is_there = || {
                let icon = NOTIFYICONIDENTIFIER {
                    cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
                    hWnd: HWND(window as *mut _),
                    uID: 1,
                    ..Default::default()
                };
                // SAFETY: `icon` çağrı bitene kadar yaşıyor.
                unsafe { Shell_NotifyIconGetRect(&icon) }.is_ok()
            };
            let settle = || thread::sleep(Duration::from_millis(400));
            settle();
            assert!(is_there());
            let track = Track { title: "Kuzu Kuzu".into(), artist: "Tarkan".into(), ..Track::default() };
            tray.follow(Some(&track), &Phase::Playing, true, true);
            tray.set_shown(false);
            settle();
            assert!(!is_there());
            tray.set_shown(true);
            settle();
            assert!(is_there());

            let target = Some(HWND(window as *mut _));
            // SAFETY: kendi penceremize, farenin göndereceği mesajın aynısı.
            unsafe { PostMessageW(target, MOUSE, WPARAM(1), LPARAM(WM_LBUTTONUP as isize)).unwrap() };
            assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(Press::Open));
            assert!(wake_running(), "ikinci açılış ilkini bulmalı");
            assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(Press::Open));

            // Windows tıklamayı kuyruğa koymuyor, doğrudan yordama gönderiyor; menü yine de açılmalı.
            let menu = || {
                // SAFETY: yalnızca pencerelere bakıyor.
                let found = unsafe { FindWindowW(w!("TiniMenu"), None) }.ok()?;
                let mut process = 0;
                // SAFETY: `process` çağrı bitene kadar yaşıyor.
                unsafe { GetWindowThreadProcessId(found, Some(&mut process)) };
                (process == std::process::id()).then_some(found)
            };
            assert!(menu().is_none());
            let tray_window = HWND(window as *mut _);
            // SAFETY: kendi pencerelerimize, Windows'un göndereceği mesajların aynısı.
            unsafe { SendNotifyMessageW(tray_window, MOUSE, WPARAM(1), LPARAM(WM_RBUTTONUP as isize)).unwrap() };
            settle();
            let opened = menu().expect("sağ tık menüyü açmalı");
            // SAFETY: yukarıdaki gibi; başka bir pencereye tıklanınca gelen mesaj.
            unsafe { SendNotifyMessageW(opened, WM_ACTIVATE, WPARAM(0), LPARAM(0)).unwrap() };
            settle();
            assert!(menu().is_none(), "başka yere tıklanınca kapanmalı");
            drop(tray);
            assert!(!is_there());
            assert!(!wake_running());
        }
    }
}

#[cfg(windows)]
pub use windows_impl::*;

#[cfg(target_os = "macos")]
use crate::app::Phase;
#[cfg(target_os = "macos")]
use crate::theme::Colors;

#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Press {
    Open,
    Toggle,
    Next,
    Previous,
    Quit,
}

#[cfg(target_os = "macos")]
#[derive(Clone, Debug, Hash, PartialEq)]
pub struct Song {
    pub title: String,
    pub artist: String,
    pub thumb: Option<String>,
}

#[cfg(target_os = "macos")]
#[derive(Clone, PartialEq)]
pub struct Now {
    pub song: Option<Song>,
    pub phase: Phase,
    pub has_next: bool,
    pub colors: Colors,
    pub glow: bool,
}

#[cfg(target_os = "macos")]
mod imp {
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

    pub fn close_running() {
        let _ = send_cmd(b"QUIT");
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
                                if let Ok(n) = stream.read(&mut buf) {
                                    match &buf[..n] {
                                        b"WAKE" => shared_cb(Press::Open),
                                        b"QUIT" => shared_cb(Press::Quit),
                                        _ => {}
                                    }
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
}

#[cfg(target_os = "macos")]
pub use imp::{Tray, close_running, is_running, wake_running};
