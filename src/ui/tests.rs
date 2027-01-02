//! Ekranları pencere açmadan resme döker: `cargo test --release resim -- --ignored`
//!
//! Resimler `TINI_RESIM` klasörüne yazılır, hesap `TINI_DATA` klasöründen okunur.
//! Her resim üç yoldan çizilip karşılaştırılıyor: yalnızca değişen yerleri çizerek
//! (uygulamanın yaptığı), baştan sona çizerek ve ekran kartıyla.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use egui::{Context, Event, PointerButton, Pos2, RawInput, Rect, Vec2, pos2, vec2};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

use crate::alarm::{Alarm, Wake};
use crate::api::{Addition, Choice, Fields, Origin, Playlist, Privacy, Profile, Rating, Track};
use crate::app::{Account, Action, App, Body, Dialog, Lazy, Panel, Phase, Section, Sleep, Tab};
use crate::feed::Target;
use crate::gpu::Gpu;
use crate::player::Speaker;
use crate::raster::{Canvas, Renderer};
use crate::settings::{Repeat, Settings, Theme};
use crate::shell::{Graphics, Screen};

struct Stage {
    ctx: Context,
    app: App,
    name: &'static str,
    size: Vec2,
    time: f64,
    events: Vec<Event>,
    /// Windows'un seçili teması.
    system: egui::Theme,
    renderer: Renderer,
    /// Son ölçümden beri arayüzü hesaplamakta ve çizimde geçen süre, kare sayısı.
    laid: Duration,
    spent: (Duration, u32),
    canvas: Vec<u32>,
    /// Ekran kartı ve parça parça çizdiği tampon.
    gpu: Option<(Gpu, ID3D11Texture2D)>,
}

impl Stage {
    fn new(name: &'static str, size: Vec2, change: impl FnOnce(&mut Settings)) -> Self {
        let ctx = Context::default();
        let mut app = App::new(&ctx, String::new());
        app.apply(Action::Volume(0.0));
        app.settings.history = false; // denemeler hesabın geçmişini doldurmasın
        change(&mut app.settings);
        let gpu = Gpu::offscreen().and_then(|mut gpu| {
            let canvas = gpu.blank((size.x as u32, size.y as u32))?;
            Ok((gpu, canvas))
        });
        let gpu = gpu.inspect_err(|e| println!("ekran kartı yok: {e}")).ok();
        let canvas = vec![0; size.x as usize * size.y as usize];
        Self {
            ctx,
            app,
            name,
            size,
            time: 0.0,
            events: Vec::new(),
            system: egui::Theme::Dark,
            renderer: Renderer::default(),
            laid: Duration::ZERO,
            spent: Default::default(),
            canvas,
            gpu,
        }
    }

    fn frame(&mut self) {
        self.time += 1.0 / 30.0;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events: std::mem::take(&mut self.events),
            focused: true,
            system_theme: Some(self.system),
            ..RawInput::default()
        };
        let start = Instant::now();
        let mut output = self.ctx.run_ui(input, |ui| {
            self.app.logic(ui.ctx());
            self.app.ui(ui);
        });
        self.laid += start.elapsed();
        let size = (self.size.x as usize, self.size.y as usize);
        self.renderer.update_textures(&output.textures_delta);
        if let Some((gpu, _)) = &mut self.gpu {
            gpu.update_textures(&output.textures_delta).unwrap();
        }
        let start = Instant::now();
        let damage = self.renderer.damage(size, 1.0, output.shapes);
        let primitives = self.ctx.tessellate(self.renderer.shapes_in(&damage), 1.0);
        let mut canvas = Canvas { pixels: &mut self.canvas, width: size.0, top: 0 };
        for area in &damage {
            self.renderer.paint(&mut canvas, *area, self.app.background(), 1.0, &primitives);
        }
        self.spent = (self.spent.0 + start.elapsed(), self.spent.1 + 1);
        self.renderer.free_textures(&output.textures_delta);
        if let Some((gpu, _)) = &mut self.gpu {
            if !damage.is_empty() {
                gpu.paint(&damage, self.app.background(), 1.0, &primitives).unwrap();
            }
            gpu.free_textures(&output.textures_delta);
        }
        output.textures_delta.clear();
    }

    fn wait(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let start = Instant::now();
        while !done(&self.app) {
            assert!(start.elapsed() < Duration::from_secs(25), "{}: {what} gelmedi", self.name);
            self.frame();
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    /// Sayfa gelene, kapaklar inene ve animasyonlar bitene kadar.
    fn settle(&mut self) {
        self.wait("sayfa", |app| !app.page().loading);
        for _ in 0..60 {
            self.frame();
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    fn point(&mut self, at: Pos2) {
        self.events.push(Event::PointerMoved(at));
        self.frame();
    }

    fn click(&mut self, at: Pos2, button: PointerButton) {
        self.point(at);
        for pressed in [true, false] {
            let modifiers = egui::Modifiers::NONE;
            self.events.push(Event::PointerButton { pos: at, button, pressed, modifiers });
            self.frame();
        }
    }

    /// Çift tıklayıp, sonraki tık buna eklenmesin diye biraz bekler.
    fn clicks(&mut self, at: Pos2, count: usize) {
        for _ in 0..count {
            self.click(at, PointerButton::Primary);
        }
        for _ in 0..20 {
            self.frame();
        }
    }

    fn scroll(&mut self, at: Pos2, y: f32) {
        self.point(at);
        for _ in 0..10 {
            self.events.push(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                source: egui::MouseWheelSource::Trackpad,
                delta: vec2(0.0, -y / 10.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            });
            self.frame();
        }
    }

    /// Fareyi `from`dan `to`ya basılı götürür ve bırakmaz.
    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.point(from);
        let (button, modifiers) = (PointerButton::Primary, egui::Modifiers::NONE);
        self.events.push(Event::PointerButton { pos: from, button, pressed: true, modifiers });
        self.frame();
        for step in 1..=5 {
            self.point(from + (to - from) * (step as f32 / 5.0));
        }
    }

    fn release(&mut self, at: Pos2) {
        let (button, modifiers) = (PointerButton::Primary, egui::Modifiers::NONE);
        self.events.push(Event::PointerButton { pos: at, button, pressed: false, modifiers });
        self.frame();
    }

    fn shot(&mut self, name: &str) {
        self.settle();
        self.capture(name);
    }

    /// Hiçbir şeyi beklemeden o anki kareyi kaydeder.
    fn capture(&mut self, name: &str) {
        let size = (self.size.x as usize, self.size.y as usize);
        // Parça parça çizilmiş kareyle baştan çizilen aynı olmalı.
        let shapes = self.renderer.shapes_in(&[crate::raster::Area {
            x0: 0,
            y0: 0,
            x1: size.0 as i32,
            y1: size.1 as i32,
        }]);
        let primitives = self.ctx.tessellate(shapes, 1.0);
        let background = self.app.background();
        let mut whole = vec![0; self.canvas.len()];
        let everything = crate::raster::Area { x0: 0, y0: 0, x1: size.0 as i32, y1: size.1 as i32 };
        let mut canvas = Canvas { pixels: &mut whole, width: size.0, top: 0 };
        self.renderer.paint(&mut canvas, everything, background, 1.0, &primitives);
        let far = |a: &[u32], b: &[u32], limit: i32| {
            let part = |pixel: u32, i: usize| i32::from(pixel.to_be_bytes()[i]);
            let differs = |(a, b): (&u32, &u32)| {
                (1..4).any(|i| (part(*a, i) - part(*b, i)).abs() > limit)
            };
            a.iter().zip(b).filter(|pair| differs(*pair)).count()
        };
        let pieces = far(&self.canvas, &whole, 1);
        let mut cards = String::from("-");
        let mut on_gpu = Vec::new();
        if let Some((gpu, canvas)) = &mut self.gpu {
            let piecewise = gpu.read(canvas).unwrap();
            gpu.paint(&[everything], background, 1.0, &primitives).unwrap();
            on_gpu = gpu.read(canvas).unwrap();
            let pieces = far(&piecewise, &on_gpu, 1);
            let share = |limit| far(&on_gpu, &whole, limit) as f64 * 100.0 / whole.len() as f64;
            let spots = far(&on_gpu, &whole, 8);
            cards = format!(
                "%{:.3} (>0), %{:.3} (>2), {spots} piksel (>8), kartın parça farkı {pieces}",
                share(0),
                share(2)
            );
            let part = |pixel: u32, i: usize| i32::from(pixel.to_be_bytes()[i]);
            let pairs = on_gpu.iter().zip(&whole).enumerate();
            let odd = pairs.filter(|(_, (a, b))| (1..4).any(|i| (part(**a, i) - part(**b, i)).abs() > 8));
            for (at, (a, b)) in odd.take(12) {
                println!("  {}-{name} ({}, {}): kart {a:06x}, işlemci {b:06x}", self.name, at % self.size.x as usize, at / self.size.x as usize);
            }
        }
        let folder = PathBuf::from(std::env::var_os("TINI_RESIM").expect("TINI_RESIM"));
        let save = |suffix: &str, pixels: &[u32]| {
            let bytes = pixels.iter().flat_map(|p| p.to_be_bytes()[1..].to_vec()).collect::<Vec<_>>();
            let path = folder.join(format!("{}-{name}{suffix}.png", self.name));
            let color = image::ColorType::Rgb8;
            image::save_buffer(path, &bytes, size.0 as u32, size.1 as u32, color).unwrap();
        };
        save("", &whole);
        if !on_gpu.is_empty() && name == "ana" {
            save("-kart", &on_gpu);
        }
        println!("{}-{name}: parça farkı {pieces} piksel, kart farkı {cards}", self.name);
    }
}

const DESKTOP: Vec2 = Vec2::new(1280.0, 800.0);

fn go(stage: &mut Stage, action: Action) {
    stage.app.apply(action);
    stage.frame();
}

#[test]
#[ignore = "internet ve hesap ister"]
fn resim_gezinme() {
    let mut stage = Stage::new("koyu", DESKTOP, |s| s.theme = Theme::Auto);
    stage.shot("ana");
    stage.scroll(pos2(700.0, 400.0), 900.0);
    stage.shot("ana-alt");
    stage.point(pos2(380.0, 500.0));
    stage.shot("ana-fare");
    go(&mut stage, Action::Go(Section::Explore));
    stage.shot("kesfet");
    go(&mut stage, Action::Go(Section::Library));
    stage.shot("kitaplik");
    go(&mut stage, Action::Go(Section::History));
    stage.shot("gecmis");
    go(&mut stage, Action::Dialog(Some(Panel::Look)));
    stage.shot("ayar-gorunum");
    for (panel, name) in [
        (Panel::Playback, "ayar-oynatma"),
        (Panel::Performance, "ayar-performans"),
        (Panel::Account, "ayar-hesap"),
    ] {
        go(&mut stage, Action::Dialog(Some(panel)));
        stage.shot(name);
    }
    go(&mut stage, Action::Dialog(None));
    stage.click(pos2(1280.0 - 170.0, 32.0), PointerButton::Primary);
    stage.shot("hesap");

    // Tema "otomatik"; Windows açığa alınınca biz de açılmalıyız.
    assert!(crate::theme::colors().dark);
    stage.system = egui::Theme::Light;
    stage.frame();
    stage.frame();
    assert!(!crate::theme::colors().dark);
    stage.shot("otomatik-acik");
}

/// Boş bir `TINI_DATA` klasörüyle çalıştırılmalı.
#[test]
#[ignore = "internet ister"]
fn oturumsuz_resim() {
    let mut stage = Stage::new("oturumsuz", DESKTOP, |s| s.theme = Theme::Dark);
    assert_eq!(stage.app.account, crate::app::Account::SignedOut);
    stage.shot("ana");
    go(&mut stage, Action::Go(Section::Library));
    stage.shot("kitaplik");
    go(&mut stage, Action::Dialog(Some(Panel::Account)));
    stage.shot("hesap");
}

/// Girişsiz de çalışanlar: arama, öneriler, sıra, akan sözler, beğenme animasyonu.
#[test]
#[ignore = "internet ister"]
fn resim_misafir() {
    let mut stage = Stage::new("misafir", DESKTOP, |s| s.theme = Theme::Dark);
    stage.settle();
    stage.click(pos2(500.0, 32.0), PointerButton::Primary);
    stage.events.push(Event::Text("daft p".into()));
    stage.wait("öneri", |app| app.query == "daft p" && app.suggestions.list.len() > 5);
    let key = |key| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    stage.events.push(key(egui::Key::ArrowDown));
    stage.shot("oneri");
    stage.events.push(key(egui::Key::Enter)); // ilk öneri seçiliyken
    stage.frame();
    stage.frame();
    assert!(matches!(&stage.app.page().body, Body::Search { query, .. } if query == "daft punk"));
    stage.shot("arama");
    stage.scroll(pos2(700.0, 500.0), 700.0);
    stage.shot("arama-alt");

    let found = stage.app.page();
    let Body::Search { feed, .. } = &found.body else { panic!() };
    let track = feed.top.as_ref().unwrap().tracks[0].clone();
    go(&mut stage, Action::Radio(track.clone()));
    stage.wait("ses", |app| app.phase != Phase::Loading);
    println!("çalıyor: {}, {:?} kbps", stage.app.phase == Phase::Playing, stage.app.kbps);
    stage.wait("sıra", |app| app.queue.len() > 5 && app.stations.len() > 2);
    go(&mut stage, Action::PlayerPage(true));
    stage.shot("sira");
    let before = stage.app.queue.iter().map(|track| track.id.clone()).collect::<Vec<_>>();
    let (from, to) = (pos2(900.0, 420.0), pos2(900.0, 560.0));
    stage.drag(from, to);
    stage.capture("surukleme");
    stage.release(to);
    stage.frame();
    let after = stage.app.queue.iter().map(|track| track.id.clone()).collect::<Vec<_>>();
    assert_ne!(before, after, "sürükleyince sıra değişmeli");
    assert_eq!(stage.app.current_track().unwrap().id, track.id, "çalan şarkı değişmemeli");

    go(&mut stage, Action::Tab(Tab::Lyrics));
    stage.wait("sözler", |app| !matches!(app.lyrics, Lazy::Loading | Lazy::NotAsked));
    let Lazy::Ready(lyrics) = &stage.app.lyrics else { panic!("söz yok") };
    assert!(lyrics.timed);
    let middle = lyrics.lines[lyrics.lines.len() / 2].start;
    stage.shot("soz-bas");
    go(&mut stage, Action::Seek(middle + 0.1));
    stage.shot("soz-orta");
    go(&mut stage, Action::Rate(track.clone(), Rating::Liked)); // girişsiz: yalnızca uyarır
    stage.app.look.liked = Some((track.id.clone(), Instant::now()));
    stage.app.queue.iter_mut().for_each(|t| t.rating = Some(Rating::Liked));
    for name in ["begeni-1", "begeni-2", "begeni-3"] {
        std::thread::sleep(Duration::from_millis(150));
        stage.frame();
        stage.capture(name);
    }
    go(&mut stage, Action::PlayerPage(false));
    let link = crate::feed::Link::new(track.artist_id.as_ref().unwrap());
    go(&mut stage, Action::Open(Target::Page(link)));
    stage.shot("sanatci");
    go(&mut stage, Action::Credits(track.clone()));
    stage.wait("jenerik", |app| !matches!(app.dialog, Some(Dialog::Text { parts: Lazy::Loading, .. })));
    stage.shot("jenerik");
}

/// En küçük pencerede, açık temayla.
#[test]
#[ignore = "internet ister"]
fn resim_misafir_dar() {
    let mut stage = Stage::new("misafir-dar", vec2(900.0, 560.0), |s| s.theme = Theme::Light);
    stage.app.query = "tarkan kuzu kuzu".into();
    go(&mut stage, Action::Search);
    stage.shot("arama");
    let Body::Search { feed, .. } = &stage.app.page().body else { panic!() };
    let songs = feed.shelves.iter().find_map(|shelf| match &shelf.items {
        crate::feed::Items::Tracks(tracks) => tracks.first().cloned(),
        _ => None,
    });
    go(&mut stage, Action::Radio(songs.unwrap()));
    stage.wait("sıra", |app| app.queue.len() > 5 && app.phase != Phase::Loading);
    go(&mut stage, Action::PlayerPage(true));
    stage.shot("sira");
    go(&mut stage, Action::Tab(Tab::Lyrics));
    stage.wait("sözler", |app| !matches!(app.lyrics, Lazy::Loading | Lazy::NotAsked));
    stage.shot("sozler");
    go(&mut stage, Action::PlayerPage(false));
    let id = "VLPLexq5cxhVyKITAzYcI7dRChk6K2P0NfMw".into();
    go(&mut stage, Action::Open(Target::List(Playlist { id, ..Playlist::default() })));
    stage.shot("liste");
    stage.click(pos2(700.0, 400.0), PointerButton::Secondary);
    stage.shot("satir-menu");
    let podcasts = crate::api::Kind::Podcasts;
    stage.app.query = "bilim".into();
    go(&mut stage, Action::Search);
    go(&mut stage, Action::SearchKind(podcasts));
    stage.settle();
    let Body::Search { feed, .. } = &stage.app.page().body else { panic!() };
    let crate::feed::Items::Cards(cards) = &feed.shelves[0].items else { panic!() };
    let podcast = cards[0].target.clone();
    go(&mut stage, Action::Open(podcast));
    stage.shot("podcast");
}

/// Yumuşak geçiş uygulamanın sırasını ilerletiyor mu; arada sıra değişirse ne oluyor?
#[test]
#[ignore = "internet ve ses aygıtı ister"]
fn gecis_sirayi_ilerletir() {
    let mut stage = Stage::new("gecis", DESKTOP, |s| (s.crossfade, s.autoplay) = (4, false));
    stage.app.query = "daft punk".into();
    go(&mut stage, Action::Search);
    go(&mut stage, Action::SearchKind(crate::api::Kind::Songs));
    stage.settle();
    let Body::Search { feed, .. } = &stage.app.page().body else { panic!() };
    let crate::feed::Items::Tracks(tracks) = &feed.shelves[0].items else { panic!() };
    let tracks = tracks[..4].to_vec();
    go(&mut stage, Action::PlayAll(tracks.clone(), 0));

    // Sona yaklaş, ikinci şarkıya hiç "yükleniyor" demeden geçilsin.
    let near_end = |stage: &mut Stage, index: usize| {
        stage.wait("ses", |app| app.current == Some(index) && app.phase == Phase::Playing);
        stage.wait("indirme", |app| app.player.downloaded() >= 1.0);
        let seconds = f64::from(stage.app.current_track().unwrap().seconds.unwrap());
        go(stage, Action::Seek(seconds - 9.0));
    };
    near_end(&mut stage, 0);
    stage.wait("geçiş", |app| {
        assert_eq!(app.phase, Phase::Playing, "geçişte ses kesildi");
        app.current == Some(1)
    });
    assert!(stage.app.player.position() < 1.0, "{}", stage.app.player.position());
    assert!(stage.app.kbps.is_some());
    stage.wait("ekler", |app| app.extras.is_some());

    // Motor üçüncü şarkıya hazırlanmışken sıradan çıkarılırsa dördüncüye geçilsin.
    near_end(&mut stage, 1);
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        stage.frame();
        std::thread::sleep(Duration::from_millis(15));
    }
    go(&mut stage, Action::Remove(2));
    stage.wait("geçiş", |app| app.current == Some(2) && app.phase == Phase::Playing);
    assert_eq!(stage.app.current_track().unwrap().id, tracks[3].id);
    stage.wait("çalma", |app| app.player.position() > 1.0);

    // Son şarkıdan sonra geçilecek bir şey yok; olağan biçimde bitsin.
    near_end(&mut stage, 2);
    stage.wait("bitiş", |app| app.phase == Phase::Idle);
}

/// Ses ve uygulama ayarları; hiçbiri ağa ya da Discord'a gitmiyor.
#[test]
#[ignore = "resim döker"]
fn resim_ayarlar() {
    let looks = [
        ("ayarlar", DESKTOP, Theme::Dark),
        ("ayarlar-dar", vec2(980.0, 560.0), Theme::Light),
    ];
    for (name, size, theme) in looks {
        let mut stage = Stage::new(name, size, |s| s.theme = theme);
        go(&mut stage, Action::Dialog(Some(Panel::Sound)));
        stage.shot("ses-kapali");
        let left = size.x / 2.0 - 380.0 + 212.0 + 28.0;
        let top = size.y / 2.0 - f32::min(580.0, size.y - 80.0) / 2.0;
        let named = |id: &str, name: &str| Speaker { id: id.into(), name: name.into() };
        stage.app.speakers =
            vec![named("a", "Hoparlör (Realtek(R) Audio)"), named("b", "Kulaklık (USB Headset)")];
        stage.click(pos2(left + 200.0, top + 164.0), PointerButton::Primary);
        stage.shot("ses-cikis");
        stage.click(pos2(left + 200.0, top + 284.0), PointerButton::Primary);
        assert_eq!(stage.app.settings.speaker, Some(named("b", "Kulaklık (USB Headset)")));
        stage.shot("ses-kulaklik");
        let bands = crate::equalizer::PRESETS[4].1;
        stage.app.settings = Settings { equalizer: true, bands, crossfade: 5, ..stage.app.settings.clone() };
        stage.shot("ses");
        // Dördüncü bandı yukarı sürükle; dar pencerede görünsün diye önce aşağı kaydır.
        stage.scroll(pos2(left + 200.0, top + 200.0), 109.0);
        let band = pos2(left + 492.0 * 0.35, top + 382.0);
        stage.drag(band, band - vec2(0.0, 40.0));
        stage.shot("ses-surukle");
        stage.release(band - vec2(0.0, 40.0));
        assert_ne!(stage.app.settings.bands, bands, "bant oynamadı");
        stage.scroll(pos2(left + 200.0, top + 200.0), 400.0);
        stage.shot("ses-alt");
        go(&mut stage, Action::Dialog(Some(Panel::Tempo)));
        stage.shot("hiz");
        // "Nightcore"u seç, sonra hızı kaydırıcıdan sonuna kadar çek.
        stage.click(pos2(left + 200.0, top + 168.0), PointerButton::Primary);
        assert_eq!((stage.app.settings.speed, stage.app.settings.pitch_follows), (1.25, true));
        stage.shot("hiz-nightcore");
        let end = pos2(left + 492.0, top + 235.0);
        stage.drag(pos2(left + 300.0, top + 235.0), end);
        stage.release(end);
        assert_eq!(stage.app.settings.speed, 2.0);
        go(&mut stage, Action::Dialog(Some(Panel::Look)));
        stage.shot("gorunum");
        go(&mut stage, Action::Dialog(Some(Panel::Playback)));
        stage.shot("oynatma");
        go(&mut stage, Action::Dialog(Some(Panel::Program)));
        stage.shot("uygulama");
        stage.app.mending.missing = vec![crate::repair::Tool::YtDlp, crate::repair::Tool::Node];
        stage.app.settings.discord = true;
        stage.app.discord_status = crate::discord::Status::Closed;
        stage.shot("uygulama-discord");
        go(&mut stage, Action::Dialog(Some(Panel::About)));
        stage.shot("hakkinda");
        stage.app.renewing.state = crate::app::Renewal::Ready("9.0.0".into());
        stage.app.renewing.notice = true;
        stage.shot("hakkinda-yeni");
        go(&mut stage, Action::Dialog(None));
        stage.shot("yeni-surum");
        go(&mut stage, Action::HideRenewal);
        stage.app.welcome(true);
        stage.shot("kuruldu");
    }
}

/// Kutuya yapıştırılan bağlantı: kartı çıkmalı, Enter şarkıyı çalmalı, listenin ve
/// sanatçının sayfasını açmalı.
#[test]
#[ignore = "internet, ses aygıtı ve TINI_DATA ister"]
fn resim_baglanti() {
    trial_folder();
    let mut stage = Stage::new("baglanti", DESKTOP, |s| (s.theme, s.autoplay) = (Theme::Dark, false));
    stage.settle();
    stage.shot("bos");
    let paste = |stage: &mut Stage, link: &str| {
        stage.app.query.clear();
        stage.click(pos2(500.0, 32.0), PointerButton::Primary);
        stage.events.push(Event::Paste(link.into()));
        stage.frame();
        stage.frame();
        assert_eq!(stage.app.query, link);
    };
    let enter = |stage: &mut Stage| {
        for pressed in [true, false] {
            let modifiers = egui::Modifiers::NONE;
            let key = egui::Key::Enter;
            stage.events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
            stage.frame();
        }
        stage.frame();
    };
    let list = "PLexq5cxhVyKITAzYcI7dRChk6K2P0NfMw";
    paste(&mut stage, &format!("https://music.youtube.com/watch?v=4D7u5KF7SP8&list={list}"));
    stage.wait("kart", |app| app.suggestions.list.len() == 2);
    frames(&mut stage, 0.5);
    stage.shot("sarki");
    enter(&mut stage);
    assert_eq!(stage.app.current_track().map(|track| track.id.as_str()), Some("4D7u5KF7SP8"));
    stage.wait("ses", |app| matches!(app.phase, Phase::Playing | Phase::Failed(_)));
    assert_eq!(stage.app.phase, Phase::Playing);

    // Kart daha gelmeden Enter.
    paste(&mut stage, &format!("https://www.youtube.com/playlist?list={list}"));
    enter(&mut stage);
    assert!(stage.app.suggestions.is_reading_link());
    stage.wait("liste", |app| matches!(&app.page().body, Body::List { tracks, .. } if tracks.len() > 90));
    stage.shot("liste");
    paste(&mut stage, "https://www.youtube.com/@tarkan");
    stage.wait("kart", |app| matches!(&app.suggestions.list[..], [crate::api::Suggestion::Card(card)] if card.is_artist()));
    frames(&mut stage, 0.5);
    stage.shot("sanatci-karti");
    enter(&mut stage);
    stage.wait("sanatçı", |app| matches!(&app.page().body, Body::Feed { feed, .. } if feed.header.is_some()));
    frames(&mut stage, 0.5);
    stage.shot("sanatci");
    paste(&mut stage, "https://open.spotify.com/track/1");
    enter(&mut stage);
    stage.wait("uyarı", |app| app.toast.is_some());
    stage.shot("yabanci");

    let mut narrow = Stage::new("baglanti-dar", vec2(980.0, 560.0), |s| (s.theme, s.autoplay) = (Theme::Light, false));
    narrow.settle();
    narrow.shot("bos");
}

/// Çeviri e-postası tuşla da yapıştırarak da yazılmalı.
#[test]
#[ignore = "resim döker, TINI_DATA ister"]
fn resim_eposta() {
    trial_folder();
    let looks = [
        ("eposta", DESKTOP, Theme::Dark, 0.0, 625.0),
        ("eposta-dar", vec2(980.0, 560.0), Theme::Light, 260.0, 295.0),
    ];
    for (name, size, theme, down, field) in looks {
        let mut stage = Stage::new(name, size, |s| {
            (s.theme, s.translate, s.translate_email) = (theme, true, String::new());
        });
        go(&mut stage, Action::Dialog(Some(Panel::Playback)));
        stage.app.translation = Lazy::Missing("Hak doldu.".into());
        let left = size.x / 2.0 - 380.0 + 212.0 + 28.0;
        stage.scroll(pos2(left + 200.0, size.y / 2.0), down);
        stage.shot("bos");
        stage.click(pos2(left + 200.0, field), PointerButton::Primary);
        for letter in "deneme@example".chars() {
            stage.events.push(Event::Text(letter.into()));
            stage.frame();
            stage.frame();
        }
        assert_eq!(stage.app.settings.translate_email, "deneme@example");
        stage.shot("yarim");
        stage.events.push(Event::Paste(".com ".into()));
        stage.frame();
        stage.frame();
        assert_eq!(stage.app.settings.translate_email, "deneme@example.com");
        assert!(matches!(stage.app.translation, Lazy::NotAsked), "yeniden denenmeyecek");
        stage.shot("tam");
        assert_eq!(Settings::load().translate_email, "deneme@example.com");
    }
}

/// Hesap isteyen ekranlar, uydurma bir hesapla: hiçbir şey gerçekten değiştirilmiyor.
#[test]
#[ignore = "internet ister"]
fn resim_hesap() {
    let mut stage = Stage::new("hesap", DESKTOP, |s| s.theme = Theme::Dark);
    let list = |id: &str, title: &str| Playlist {
        id: id.into(),
        title: title.into(),
        subtitle: "Oynatma listesi • Deneme".into(),
        ..Playlist::default()
    };
    let ours = list("VLPLexq5cxhVyKITAzYcI7dRChk6K2P0NfMw", "Uzun yol");
    let pretend = |app: &mut App| {
        app.account = Account::SignedIn;
        app.library_error = None;
        app.playlists = vec![
            list("VLLM", "Beğendiğiniz müzikler"),
            ours.clone(),
            list("VLPL2", "Spor"),
            list("VLPL3", "Ders çalışırken"),
        ];
        let name = "Deneme".into();
        app.profile = Some(Profile { name, ..Profile::default() });
        app.premium = Some(true);
    };
    pretend(&mut stage.app);
    go(&mut stage, Action::Open(Target::List(ours.clone())));
    stage.settle();
    let fields =
        Fields { title: "Uzun yol".into(), about: "Akşam".into(), privacy: Privacy::Private };
    if let Body::List { details, tracks, list, .. } = &mut stage.app.pages.last_mut().unwrap().body {
        (details.own, details.saved) = (Some(fields), None);
        list.title = "Uzun yol".into();
        for (i, track) in tracks.iter_mut().enumerate() {
            track.origin = Some(Origin::List(i.to_string()));
            track.saved = Some(i % 2 == 0);
            track.rating = Some(if i % 3 == 0 { Rating::Liked } else { Rating::None });
        }
    }
    stage.shot("liste");
    stage.click(pos2(900.0, 210.0), PointerButton::Secondary);
    stage.shot("satir-menu");
    stage.click(pos2(620.0, 780.0), PointerButton::Primary);
    stage.drag(pos2(900.0, 160.0), pos2(900.0, 390.0));
    stage.capture("surukleme");
    // Bırakmadan önce fareyi geri götür ki hiçbir şey gönderilmesin.
    stage.point(pos2(900.0, 160.0));
    stage.release(pos2(900.0, 160.0));

    go(&mut stage, Action::AddTo("Get Lucky".into(), Addition::Videos(vec!["x".into()])));
    stage.wait("yanıt", |app| {
        !matches!(&app.dialog, Some(Dialog::AddTo(dialog)) if matches!(dialog.choices, Lazy::Loading))
    });
    pretend(&mut stage.app);
    let choice = |title: &str, contains| Choice {
        list: Playlist { subtitle: "7 parça".into(), ..list("VLPL2", title) },
        contains,
        add: Default::default(),
        remove: Some(Default::default()),
    };
    if let Some(Dialog::AddTo(dialog)) = &mut stage.app.dialog {
        let choices = [("Uzun yol", true), ("Spor", false), ("Ders çalışırken", false)];
        dialog.choices = Lazy::Ready(choices.map(|(title, on)| choice(title, on)).into());
    }
    stage.shot("listeye-ekle");
    go(&mut stage, Action::NewList(None));
    stage.events.push(Event::Text("Yaz akşamı".into()));
    stage.shot("yeni-liste");
    let Some(Dialog::List(form)) = &stage.app.dialog else { panic!() };
    assert_eq!(form.fields.title, "Yaz akşamı", "pencere açılınca doğrudan yazılabilmeli");
    go(&mut stage, Action::EditList);
    stage.shot("duzenle");
    go(&mut stage, Action::AskDelete);
    stage.shot("sil");
    go(&mut stage, Action::Dialog(Some(Panel::Playback)));
    stage.shot("ayar-oynatma");
}

/// Kaydırırken bir kareyi işlemcinin ve ekran kartının kaç ms'de çizdiği.
#[test]
#[ignore = "internet ve hesap ister"]
fn cizim_hizi() {
    let mut stage = Stage::new("hiz", vec2(1920.0, 1040.0), |s| s.theme = Theme::Dark);
    stage.settle();
    stage.spent = Default::default();
    for _ in 0..6 {
        stage.scroll(pos2(900.0, 500.0), 200.0);
        stage.scroll(pos2(900.0, 500.0), -200.0);
    }
    let ms = |time: Duration, count: u32| time.as_secs_f64() * 1000.0 / f64::from(count.max(1));
    println!("işlemci: {:.1} ms/kare", ms(stage.spent.0, stage.spent.1));

    // Aynı kareyi gizli bir pencereye bas; arada pencere işlemciyle kart arasında gidip gelsin.
    use winit::platform::windows::EventLoopBuilderExtWindows;
    let events = winit::event_loop::EventLoop::builder().with_any_thread(true).build().unwrap();
    let hidden = winit::window::Window::default_attributes()
        .with_inner_size(winit::dpi::PhysicalSize::new(1920, 1040))
        .with_decorations(false)
        .with_visible(false);
    #[expect(deprecated, reason = "döngüyü çalıştırmadan pencere açmanın tek yolu")]
    let window = std::rc::Rc::new(events.create_window(hidden).unwrap());
    let everything = crate::raster::Area { x0: 0, y0: 0, x1: 1920, y1: 1040 };
    let background = stage.app.background();
    for round in 0..2 {
        let context = softbuffer::Context::new(window.clone()).unwrap();
        let mut surface = softbuffer::Surface::new(&context, window.clone()).unwrap();
        surface.resize(1920.try_into().unwrap(), 1040.try_into().unwrap()).unwrap();
        let mut buffer = surface.buffer_mut().unwrap();
        buffer.fill(0);
        buffer.present().unwrap();
        drop(surface);

        let mut gpu = crate::shell::start_gpu(&window, &stage.renderer).unwrap();
        gpu.resize((1920, 1040)).unwrap();
        let mut time = Duration::ZERO;
        for _ in 0..60 {
            let start = Instant::now();
            let primitives = stage.ctx.tessellate(stage.renderer.shapes_in(&[everything]), 1.0);
            gpu.paint(&[everything], background, 1.0, &primitives).unwrap();
            time += start.elapsed();
        }
        println!("{} ({}. tur): {:.1} ms/kare", gpu.name, round + 1, ms(time, 60));
    }
}

#[test]
#[ignore = "internet ve hesap ister"]
fn resim_calma() {
    let mut stage = Stage::new("calma", DESKTOP, |s| s.theme = Theme::Dark);
    stage.app.query = "daft punk".into();
    go(&mut stage, Action::Search);
    go(&mut stage, Action::SearchKind(crate::api::Kind::Songs));
    stage.shot("arama");
    stage.clicks(pos2(600.0, 200.0), 2);
    stage.wait("ses", |app| app.phase == Phase::Playing || matches!(app.phase, Phase::Failed(_)));
    println!("çalıyor: {:?}, {:?} kbps", stage.app.phase == Phase::Playing, stage.app.kbps);
    stage.wait("sıra", |app| app.queue.len() > 5);
    stage.wait("ekler", |app| app.extras.is_some());
    stage.shot("cubuk");
    stage.click(pos2(600.0, 260.0), PointerButton::Secondary);
    stage.shot("menu");
    stage.click(pos2(20.0, 700.0), PointerButton::Primary);
    go(&mut stage, Action::PlayerPage(true));
    stage.shot("sira");
    go(&mut stage, Action::Tab(Tab::Lyrics));
    stage.wait("sözler", |app| !matches!(app.lyrics, Lazy::Loading | Lazy::NotAsked));
    stage.shot("sozler");
    go(&mut stage, Action::Tab(Tab::Related));
    stage.wait("benzer", |app| !matches!(app.related, Lazy::Loading | Lazy::NotAsked));
    stage.shot("benzer");
    go(&mut stage, Action::PlayerPage(false));
    // Çalan şarkının sanatçısı ve albümü
    let track = stage.app.current_track().cloned().unwrap();
    if let Some(id) = &track.artist_id {
        let link = crate::feed::Link::new(id);
        go(&mut stage, Action::Open(crate::feed::Target::Page(link)));
        stage.shot("sanatci");
    }
    if let Some(album) = super::widgets::album_of(&track) {
        go(&mut stage, Action::Open(album));
        stage.shot("album");
    }
}

#[test]
#[ignore = "internet ve hesap ister"]
fn resim_acik() {
    let mut stage = Stage::new("acik", vec2(1180.0, 740.0), |s| (s.theme, s.accent) = (Theme::Light, 3));
    stage.shot("ana");
    stage.wait("listeler", |app| app.playlists.len() > 1);
    let list = stage.app.playlists[1].clone();
    go(&mut stage, Action::Open(crate::feed::Target::List(list.clone())));
    stage.shot("liste");
    go(&mut stage, Action::PlayPage { index: 1, shuffle: false });
    stage.wait("ses", |app| app.phase != Phase::Loading);
    stage.shot("calan");
    go(&mut stage, Action::PlayerPage(true));
    stage.shot("sira");
    stage.app.graphics = Graphics::Gpu("Örnek Ekran Kartı".into());
    go(&mut stage, Action::Dialog(Some(Panel::Performance)));
    stage.shot("ayar");
}

#[test]
#[ignore = "internet ve hesap ister"]
fn resim_dar() {
    let small = vec2(980.0, 560.0);
    let mut stage = Stage::new("dar", small, |s| s.theme = Theme::Dark);
    stage.shot("ana");
    stage.wait("listeler", |app| app.playlists.len() > 1);
    let list = stage.app.playlists[1].clone();
    go(&mut stage, Action::PlayList { list: list.clone(), shuffle: true });
    go(&mut stage, Action::Open(crate::feed::Target::List(list)));
    stage.wait("ses", |app| app.phase == Phase::Playing);
    stage.shot("liste");
    stage.app.settings.small_sidebar = true;
    stage.shot("menu");
    go(&mut stage, Action::PlayerPage(true));
    stage.shot("sira");
    go(&mut stage, Action::Dialog(Some(Panel::Look)));
    stage.shot("ayar");
}

/// Hesapsız bir aramadan ilk birkaç şarkı.
fn songs(stage: &mut Stage, query: &str) -> Vec<Track> {
    stage.app.query = query.into();
    go(stage, Action::Search);
    go(stage, Action::SearchKind(crate::api::Kind::Songs));
    stage.settle();
    let Body::Search { feed, .. } = &stage.app.page().body else { panic!() };
    let crate::feed::Items::Tracks(tracks) = &feed.shelves[0].items else { panic!() };
    tracks.iter().take(8).cloned().collect()
}

/// Şarkı satırında tek tık boş, çift tık ve soldaki oynat düğmesi başlatıp durdurur.
#[test]
#[ignore = "internet, ses aygıtı ve TINI_DATA ister"]
fn resim_tiklama() {
    trial_folder();
    let mut stage = Stage::new("tiklama", DESKTOP, |s| (s.theme, s.autoplay) = (Theme::Dark, false));
    let tracks = songs(&mut stage, "daft punk");
    // Aramada ve sırada ikinci satır; sanatçının adına değil, boş yerine.
    for (place, body, play) in [("arama", 780.0, 300.0), ("sira", 1150.0, 764.0)] {
        if place == "sira" {
            go(&mut stage, Action::PlayAll(tracks.clone(), 0));
            stage.wait("ses", |app| app.phase == Phase::Playing);
            go(&mut stage, Action::PlayerPage(true));
        }
        let y = if place == "sira" { 325.0 } else { 212.0 };
        let (body, play) = (pos2(body, y), pos2(play, y));
        let (current, phase) = (stage.app.current, stage.app.phase.clone());
        stage.clicks(body, 1);
        assert!(stage.app.current == current && stage.app.phase == phase, "{place}: tek tık çaldı");
        stage.point(play);
        stage.shot(&format!("{place}-oynat"));

        let phase = |stage: &Stage| stage.app.phase.clone();
        stage.clicks(body, 2);
        let id = |stage: &Stage| stage.app.current_track().map(|track| track.id.clone());
        assert_eq!(id(&stage), Some(tracks[1].id.clone()), "{place}: çift tık başka şarkı açtı");
        stage.wait("ses", |app| app.phase == Phase::Playing);
        stage.clicks(body, 1);
        assert_eq!(phase(&stage), Phase::Playing, "{place}: tek tık durdurdu");
        stage.clicks(body, 2);
        assert_eq!(phase(&stage), Phase::Paused, "{place}: çift tık durdurmadı");
        stage.clicks(body, 3);
        assert_eq!(phase(&stage), Phase::Playing, "{place}: üçlü tık");
        stage.clicks(play, 1);
        assert_eq!(phase(&stage), Phase::Paused, "{place}: oynat düğmesi durdurmadı");
        stage.clicks(play, 1);
        assert_eq!(phase(&stage), Phase::Playing, "{place}: oynat düğmesi sürdürmedi");
        stage.clicks(play, 2);
        assert_eq!(phase(&stage), Phase::Paused, "{place}: oynat düğmesine çift tık bir kez saymalı");
    }

    // Başka yerden çalan şarkının albümündeki düğmesi onu baştan başlatmamalı.
    go(&mut stage, Action::PlayerPage(false));
    go(&mut stage, Action::Open(super::widgets::album_of(&tracks[0]).unwrap()));
    stage.settle();
    let Body::List { tracks, .. } = &stage.app.page().body else { panic!() };
    let track = tracks[0].clone();
    go(&mut stage, Action::Play(track));
    stage.wait("ses", |app| app.phase == Phase::Playing);
    let play = pos2(604.0, 105.0);
    stage.clicks(play, 1);
    assert_eq!(stage.app.phase, Phase::Paused);
    assert_eq!(stage.app.queue.len(), 1, "albüm sıraya girdi");
    stage.point(play);
    stage.shot("album-oynat");
}

/// Şarkı kutuları ve aramanın en iyi sonucu da satırlar gibi: tek tık boş, çift tık çalar.
#[test]
#[ignore = "TINI_DATA ister"]
fn kutu_tiklama() {
    use crate::feed::{Card, Top};
    trial_folder();
    let mut stage = Stage::new("kutu", DESKTOP, |_| ());
    let track = Track { id: "abcdefghijk".into(), title: "Şarkı".into(), ..Track::default() };
    let title = track.title.clone();
    let (subtitle, names) = (String::new(), Vec::new());
    let card = Card { title, subtitle, names, thumb: None, target: Target::Song(track) };
    let top = Top { card: card.clone(), tracks: Vec::new(), shuffle: None };
    let mut time = 0.0;
    let mut clicks = |stage: &mut Stage, at: Pos2, count: usize, draw: &dyn Fn(&mut egui::Ui, &mut super::widgets::Kit<'_>)| {
        let mut played = 0;
        time += 5.0;
        let mut events = vec![vec![], vec![Event::PointerMoved(at)], vec![]];
        for _ in 0..count {
            for pressed in [true, false] {
                let (button, modifiers) = (PointerButton::Primary, Default::default());
                events.push(vec![Event::PointerButton { pos: at, button, pressed, modifiers }]);
            }
        }
        for events in events {
            time += 0.03;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, DESKTOP)),
                time: Some(time),
                events,
                ..RawInput::default()
            };
            let mut actions = Vec::new();
            let app = &mut stage.app;
            stage.ctx.run_ui(input, |ui| draw(ui, &mut kit!(app, &mut actions))).textures_delta.clear();
            played += actions.iter().filter(|action| matches!(action, Action::Play(_))).count();
        }
        played
    };
    let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 258.0));
    let one = |ui: &mut egui::Ui, kit: &mut super::widgets::Kit<'_>| super::widgets::card(ui, kit, &card, rect, 0);
    let best = |ui: &mut egui::Ui, kit: &mut super::widgets::Kit<'_>| super::pages::top_view(ui, kit, &top);
    let (body, play) = (pos2(60.0, 60.0), pos2(170.0, 170.0));
    let found = [1, 2, 3].map(|count| clicks(&mut stage, body, count, &one));
    assert_eq!(found, [0, 1, 1], "kutu");
    let found = [1, 2, 3].map(|count| clicks(&mut stage, play, count, &one));
    assert_eq!(found, [1, 1, 1], "kutunun oynat düğmesi");
    let found = [1, 2, 3].map(|count| clicks(&mut stage, body, count, &best));
    assert_eq!(found, [0, 1, 1], "en iyi sonuç");
    let found = [1, 2, 3].map(|count| clicks(&mut stage, pos2(220.0, 145.0), count, &best));
    assert_eq!(found, [1, 1, 1], "en iyi sonucun oynat düğmesi");
}

/// Yazılardaki adlar: sanatçı ve albüm sayfasını açar, çubuktaki şarkı adı oynatıcıyı büyütür;
/// satırın öteki yerlerinde tek tık boş kalır.
#[test]
#[ignore = "TINI_DATA ister"]
fn ad_tiklama() {
    use super::widgets::{Kit, Row, card, track_row};
    use crate::api::Name;
    use crate::feed::Card;
    trial_folder();
    let mut stage = Stage::new("ad", DESKTOP, |s| s.theme = Theme::Dark);
    let name = |text: &str, id: &str| Name { text: text.into(), id: id.into() };
    let track = Track {
        id: "abcdefghijk".into(),
        title: "Karaca".into(),
        artist: "Ahiyan ve Işık".into(),
        artist_id: Some("UC1".into()),
        artists: vec![name("Ahiyan", "UC1"), name("Işık", "UC2")],
        album: Some("Old Tape".into()),
        album_id: Some("MPREb_1".into()),
        ..Track::default()
    };
    let time = std::cell::Cell::new(0.0);
    // Bir noktaya tıklar, istenenleri kısaca yazar.
    let click = |stage: &mut Stage, at: Pos2, count: usize, draw: &dyn Fn(&mut egui::Ui, &mut Kit<'_>)| {
        time.set(time.get() + 5.0);
        let mut events = vec![vec![], vec![Event::PointerMoved(at)], vec![]];
        for _ in 0..count {
            for pressed in [true, false] {
                let (button, modifiers) = (PointerButton::Primary, Default::default());
                events.push(vec![Event::PointerButton { pos: at, button, pressed, modifiers }]);
            }
        }
        let mut said = Vec::new();
        for events in events {
            time.set(time.get() + 0.03);
            let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, DESKTOP));
            let input = RawInput { screen_rect, time: Some(time.get()), events, ..RawInput::default() };
            let mut actions = Vec::new();
            let app = &mut stage.app;
            stage.ctx.run_ui(input, |ui| draw(ui, &mut kit!(app, &mut actions))).textures_delta.clear();
            said.extend(actions.iter().filter_map(|action| match action {
                Action::Open(Target::Page(link)) => Some(link.id.clone()),
                Action::Open(Target::List(list)) => Some(list.id.clone()),
                Action::Play(_) => Some("çal".into()),
                _ => None,
            }));
        }
        said.join(" ")
    };
    // Soldan sağa tıklaya tıklaya gidip karşılaşılanları sırayla toplar.
    let sweep = |stage: &mut Stage, y: f32, until: f32, draw: &dyn Fn(&mut egui::Ui, &mut Kit<'_>)| {
        let mut found = Vec::<String>::new();
        for x in (0..until as usize).step_by(5) {
            let said = click(stage, pos2(x as f32 + 0.5, y), 1, draw);
            if found.last() != Some(&said) {
                found.push(said);
            }
        }
        found.iter().map(|said| if said.is_empty() { "-" } else { said }).collect::<Vec<_>>().join(" ")
    };
    let rect = Rect::from_min_size(Pos2::ZERO, vec2(900.0, 56.0));
    let row = |ui: &mut egui::Ui, kit: &mut Kit<'_>| {
        if track_row(ui, kit, rect, &track, Row::default()) {
            kit.actions.push(Action::Play(track.clone()));
        }
    };
    assert_eq!(sweep(&mut stage, 38.0, 500.0, &row), "çal - UC1 - UC2 -", "sanatçılar");
    assert_eq!(sweep(&mut stage, 18.0, 500.0, &row), "çal -", "şarkının adı");
    assert_eq!(sweep(&mut stage, 28.0, 800.0, &row), "çal - MPREb_1 -", "albüm");
    let (text, blank) = (pos2(70.0, 38.0), pos2(400.0, 28.0));
    assert_eq!(click(&mut stage, blank, 2, &row), "çal");
    assert_eq!(click(&mut stage, text, 2, &row), "UC1 UC1", "ada çift tık çalmamalı");

    let list = Playlist { id: "MPREb_1".into(), ..Playlist::default() };
    let (title, subtitle) = ("Old Tape".to_owned(), "Albüm • Ahiyan".to_owned());
    let names = vec![name("Ahiyan", "UC1")];
    let album = Card { title, subtitle, names, thumb: None, target: Target::List(list) };
    let rect = Rect::from_min_size(Pos2::ZERO, vec2(200.0, 258.0));
    let draw = |ui: &mut egui::Ui, kit: &mut Kit<'_>| card(ui, kit, &album, rect, 0);
    assert_eq!(sweep(&mut stage, 220.0, 220.0, &draw), "MPREb_1 -", "kutunun adı bir kez açmalı");
    assert_eq!(sweep(&mut stage, 240.0, 220.0, &draw), "MPREb_1 UC1 MPREb_1 -", "kutunun altı");
}

/// Gerçek sayfalarda adlar: çubuk, satır, kutu, albüm başlığı.
#[test]
#[ignore = "internet, ses aygıtı ve TINI_DATA ister"]
fn resim_adlar() {
    trial_folder();
    let mut stage = Stage::new("adlar", DESKTOP, |s| (s.theme, s.autoplay) = (Theme::Dark, false));
    let tracks = songs(&mut stage, "ahiyan karaca");
    let track = tracks.iter().find(|track| track.album_id.is_some()).unwrap().clone();
    println!("{:?} / {:?} {:?} / {:?}", track.title, track.artist, track.artists, track.album);
    go(&mut stage, Action::Play(track.clone()));
    stage.wait("ses", |app| app.phase == Phase::Playing);
    let (title, artist) = (pos2(90.0, 752.0), pos2(90.0, 772.0));
    stage.point(title);
    stage.shot("cubuk-ad");
    stage.point(artist);
    stage.shot("cubuk-sanatci");
    stage.point(pos2(44.0, 760.0));
    stage.shot("cubuk-kapak");
    stage.clicks(title, 2);
    assert!(stage.app.player_page, "çift tık bir kez açmalı");
    stage.clicks(artist, 1);
    assert!(!stage.app.player_page);
    let id = track.artist_id.clone().unwrap();
    assert!(matches!(&stage.app.page().body, Body::Feed { link, .. } if link.id == id));
    stage.point(pos2(640.0, 400.0));
    stage.shot("sanatci");
    go(&mut stage, Action::Open(super::widgets::album_of(&track).unwrap()));
    stage.settle();
    let Body::List { list, .. } = &stage.app.page().body else { panic!() };
    println!("{:?} {:?}", list.subtitle, list.names);
    assert!(list.names.iter().any(|name| name.id == id), "albümün sanatçısı");
    stage.shot("album");
    go(&mut stage, Action::Go(Section::Explore));
    stage.settle();
    stage.point(pos2(390.0, 384.0));
    stage.shot("kutu");
    drop(stage);

    // Dar pencerede başlık tek satır; sanatçı orada da tıklanmalı.
    let mut stage = Stage::new("adlar-dar", vec2(900.0, 560.0), |s| s.theme = Theme::Light);
    go(&mut stage, Action::Open(super::widgets::album_of(&track).unwrap()));
    stage.settle();
    stage.point(pos2(440.0, 128.0));
    stage.shot("album");
    stage.clicks(pos2(440.0, 128.0), 1);
    assert!(matches!(&stage.app.page().body, Body::Feed { link, .. } if link.id == id));
}

/// Sayfa değiştirince kapaklar ne kadar sonra yerinde? İlk geliş, geri dönüş, yeniden açılış.
#[test]
#[ignore = "internet ve TINI_DATA ister"]
fn kapak_hizi() {
    use crate::feed::Link;
    let folder = trial_folder();
    let visit = |stage: &mut Stage, name: &str, action: Action| {
        let start = Instant::now();
        go(stage, action);
        while stage.app.page().loading {
            assert!(start.elapsed() < Duration::from_secs(25), "{name} gelmedi");
            stage.frame();
            std::thread::sleep(Duration::from_millis(4));
        }
        let page = start.elapsed();
        stage.frame();
        let first = stage.app.covers.missing();
        let (first, stored) = (first.len(), first.iter().filter(|(_, stored)| *stored).count());
        while !stage.app.covers.missing().is_empty() && start.elapsed() < Duration::from_secs(12) {
            stage.frame();
            std::thread::sleep(Duration::from_millis(4));
        }
        let covers = start.elapsed() - page;
        println!("{name:<22} sayfa {:>5} ms, sonra kapaklar {:>5} ms ({first} eksikti, {stored} diskte)", page.as_millis(), covers.as_millis());
    };
    let artist = |id: &str| Action::Open(Target::Page(Link::new(id)));
    let mut stage = Stage::new("kapak", vec2(1600.0, 900.0), |_| ());
    let mut find = |query: &str| songs(&mut stage, query)[0].artist_id.clone().unwrap();
    let (daft, tarkan) = (find("daft punk"), find("tarkan"));
    drop(stage);
    let _ = std::fs::remove_dir_all(folder.join("kapaklar"));
    for turn in ["ilk açılış", "yeni açılış"] {
        println!("-- {turn}");
        let mut stage = Stage::new("kapak", vec2(1600.0, 900.0), |_| ());
        stage.wait("sayfa", |app| !app.page().loading);
        visit(&mut stage, "keşfet", Action::Go(Section::Explore));
        visit(&mut stage, "sanatçı 1", artist(&daft));
        visit(&mut stage, "sanatçı 2", artist(&tarkan));
        visit(&mut stage, "geri (sanatçı 1)", Action::Back);
        visit(&mut stage, "geri (keşfet)", Action::Back);
        visit(&mut stage, "ana sayfa", Action::Go(Section::Home));
        visit(&mut stage, "yine keşfet", Action::Go(Section::Explore));
        visit(&mut stage, "yine sanatçı 1", artist(&daft));
        println!("bellekte {} KB kapak", stage.app.covers.bytes() / 1024);
    }
}

/// Deneme klasöründe miyiz? Kullanıcının dosyalarına yazan testler bunsuz başlamasın.
fn trial_folder() -> PathBuf {
    let folder = PathBuf::from(std::env::var_os("TINI_DATA").expect("önce TINI_DATA ayarlanmalı"));
    for name in ["sira.json", "kalinan_yer.json", "dinlenenler.jsonl", "ayarlar.json"] {
        let _ = std::fs::remove_file(folder.join(name));
    }
    folder
}

fn frames(stage: &mut Stage, time: f32) {
    let start = Instant::now();
    while start.elapsed().as_secs_f32() < time {
        stage.frame();
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// Çalma, hız menüsü ve görselleştirici; sonra kapat, aç ve kaldığın yerden sür.
#[test]
#[ignore = "internet, ses aygıtı ve TINI_DATA ister"]
fn resim_devam() {
    let folder = trial_folder();
    let mut stage = Stage::new("devam", DESKTOP, |s| (s.theme, s.autoplay) = (Theme::Dark, false));
    assert!(stage.app.queue.is_empty() && stage.app.current.is_none());
    let tracks = songs(&mut stage, "daft punk");
    go(&mut stage, Action::PlayAll(tracks.clone(), 2));
    stage.wait("ses", |app| app.phase == Phase::Playing);
    go(&mut stage, Action::PlayerPage(true));
    go(&mut stage, Action::Seek(75.0));
    frames(&mut stage, 2.0);
    stage.capture("cubuklar-1");
    frames(&mut stage, 0.4);
    stage.capture("cubuklar-2");
    let bars = stage.app.look.spectrum.bars;
    assert!(bars.iter().any(|bar| *bar > 0.2), "çubuklar kıpırdamıyor: {bars:?}");

    let button = pos2(DESKTOP.x - 306.0, DESKTOP.y - 36.0);
    stage.click(button, PointerButton::Primary);
    stage.shot("menu");
    let slowed = Settings { speed: 0.85, pitch_follows: true, ..stage.app.settings.clone() };
    go(&mut stage, Action::Change(slowed));
    go(&mut stage, Action::Sleep(Some(Sleep::after(30))));
    stage.shot("menu-secili");
    stage.click(pos2(300.0, 90.0), PointerButton::Primary);
    stage.shot("rozetler");
    go(&mut stage, Action::PlayerPage(false));
    let at = stage.app.position();
    assert!((75.0..95.0).contains(&at), "{at}");
    drop(stage); // pencereyi kapatmak gibi

    for file in ["sira.json", "kalinan_yer.json"] {
        println!("{file}: {} bayt", std::fs::metadata(folder.join(file)).unwrap().len());
    }
    let mut stage = Stage::new("devam", DESKTOP, |_| {});
    stage.shot("acilis");
    let ids = |tracks: &[Track]| tracks.iter().map(|track| track.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&stage.app.queue), ids(&tracks));
    assert_eq!((stage.app.current, &stage.app.phase), (Some(2), &Phase::Idle));
    assert!((stage.app.position() - at).abs() < 0.3, "{} / {at}", stage.app.position());
    assert!((stage.app.settings.speed - 0.85).abs() < 0.001);
    go(&mut stage, Action::PlayerPage(true));
    stage.shot("acilis-sayfa");

    // Çalmadan önce başka yere atlansa da oradan başlasın.
    go(&mut stage, Action::Toggle);
    stage.wait("ses", |app| app.phase == Phase::Playing);
    let resumed = stage.app.player.position();
    assert!((resumed - at).abs() < 1.5, "{resumed} / {at}");
    frames(&mut stage, 1.0);
    go(&mut stage, Action::Previous); // başa sarar
    frames(&mut stage, 0.5);
    assert!(stage.app.current == Some(2) && stage.app.position() < 3.0);
    drop(stage);

    let mut stage = Stage::new("devam", DESKTOP, |_| {});
    go(&mut stage, Action::Seek(120.0));
    assert_eq!(stage.app.position(), 120.0);
    go(&mut stage, Action::Toggle);
    stage.wait("ses", |app| app.phase == Phase::Playing);
    let resumed = stage.app.player.position();
    assert!((119.5..122.0).contains(&resumed), "{resumed}");
    // Sıradakine geçince o şarkı baştan başlasın.
    go(&mut stage, Action::Next);
    stage.wait("ses", |app| app.current == Some(3) && app.phase == Phase::Playing);
    assert!(stage.app.player.position() < 2.0);
}

/// Uyku zamanlayıcı süreyle de şarkının sonuyla da durdurmalı; dinlenen sayılmalı.
#[test]
#[ignore = "internet, ses aygıtı ve TINI_DATA ister"]
fn uyku_muzigi_durdurur() {
    let folder = trial_folder();
    let mut stage = Stage::new("uyku", DESKTOP, |s| (s.crossfade, s.autoplay) = (5, false));
    let tracks = songs(&mut stage, "tarkan");
    go(&mut stage, Action::PlayAll(tracks.clone(), 0));
    stage.wait("ses", |app| app.phase == Phase::Playing);

    // Süreyle: son on saniyede kısılıp durmalı, sonra düğmeyle sürmeli.
    let start = Instant::now();
    go(&mut stage, Action::Sleep(Some(Sleep::At(15, start + Duration::from_secs(4)))));
    stage.wait("uyku", |app| app.phase == Phase::Paused);
    let took = start.elapsed().as_secs_f32();
    assert!((3.9..4.6).contains(&took), "{took}");
    assert!(stage.app.sleep.is_none());
    go(&mut stage, Action::Toggle);
    assert_eq!(stage.app.phase, Phase::Playing);

    // Vazgeçince durmamalı.
    go(&mut stage, Action::Sleep(Some(Sleep::At(15, Instant::now() + Duration::from_secs(1)))));
    go(&mut stage, Action::Sleep(None));
    frames(&mut stage, 1.5);
    assert_eq!(stage.app.phase, Phase::Playing);

    // Windows habersiz kapanırsa ses düzeyi gibi ayarlar kaybolmasın.
    assert_ne!(Settings::default().volume, 0.0);
    stage.wait("ayarların yazılması", |_| Settings::load().volume == 0.0);

    // Şarkı bitince: yumuşak geçiş açık olsa da sıradaki çalmaya başlamamalı.
    stage.wait("indirme", |app| app.player.downloaded() >= 1.0);
    let length = f64::from(stage.app.current_track().unwrap().seconds.unwrap());
    frames(&mut stage, 1.0);
    go(&mut stage, Action::Seek(length - 28.0));
    let faster = Settings { speed: 2.0, ..stage.app.settings.clone() };
    go(&mut stage, Action::Change(faster));
    go(&mut stage, Action::Sleep(Some(Sleep::SongEnd)));
    let left = stage.app.sleep_left().unwrap();
    assert!((12.0..15.0).contains(&left), "{left}");
    stage.wait("şarkı sonu", |app| app.phase != Phase::Playing);
    assert_eq!((stage.app.current, &stage.app.phase), (Some(1), &Phase::Idle));
    assert_eq!(stage.app.position(), 0.0);
    assert!(stage.app.sleep.is_none());
    frames(&mut stage, 0.5);
    assert_eq!(stage.app.phase, Phase::Idle);

    // 4 + 1,5 + 1 + 14 saniye dinlendi; atlanan kısım sayılmadı. Yarım dakika etmediği
    // için istatistiklere yazılmamalı.
    assert!(!folder.join("dinlenenler.jsonl").exists(), "az dinlenen şarkı sayıldı");
}

/// Uydurma bir yılın istatistikleri; şarkılar gerçek, sayılar değil.
#[test]
#[ignore = "internet ve TINI_DATA ister"]
fn resim_istatistik() {
    trial_folder();
    let mut stage = Stage::new("istatistik", DESKTOP, |s| s.theme = Theme::Dark);
    go(&mut stage, Action::Go(Section::Stats));
    stage.shot("bos");
    let mut tracks = Vec::new();
    for query in ["daft punk", "tarkan", "sezen aksu", "the weeknd"] {
        tracks.extend(songs(&mut stage, query));
    }
    let now = crate::stats::now();
    let mut seed = 7u64;
    let mut random = |below: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % below
    };
    for ago in 0..420i64 {
        for _ in 0..random(14) {
            // Baştaki şarkılar daha sık gelsin ki sıralama belli olsun.
            let track = &tracks[(random(32) * random(32) / 32) as usize % tracks.len()];
            let seconds = track.seconds.unwrap_or(200).min(60 + random(300) as u32);
            let at = now - ago * 86_400;
            crate::stats::add(&crate::stats::Play { at, seconds, track: track.clone() }).unwrap();
        }
    }
    go(&mut stage, Action::Go(Section::Stats));
    stage.shot("hafta");
    let Body::Stats(page) = &stage.app.page().body else { panic!() };
    let periods = page.periods.iter().map(|(period, _)| *period).collect::<Vec<_>>();
    println!("{:?}", page.periods);
    go(&mut stage, Action::Period(periods[1]));
    stage.point(pos2(700.0, 400.0));
    frames(&mut stage, 1.2);
    stage.capture("ay");
    stage.scroll(pos2(700.0, 500.0), 900.0);
    stage.shot("ay-alt");
    go(&mut stage, Action::Period(periods[2]));
    stage.shot("yil");
    go(&mut stage, Action::Period(*periods.last().unwrap()));
    stage.shot("tumu");
    stage.scroll(pos2(700.0, 500.0), 3000.0);
    stage.shot("karisiklar");
    // Karışık, sıradan bir liste gibi açılmalı ve çalınmalı.
    stage.app.refresh_mixes();
    stage.wait("karışıklar", |app| app.mixes.is_some());
    go(&mut stage, Action::Go(Section::Home));
    stage.shot("ana-karisik");
    let shelf = stage.app.mixes.clone().unwrap();
    let crate::feed::Items::Cards(cards) = shelf.items else { panic!() };
    println!("{:?}", cards.iter().map(|card| &card.title).collect::<Vec<_>>());
    go(&mut stage, Action::Open(cards[1].target.clone()));
    stage.shot("karisik");
    let Body::List { tracks, .. } = &stage.app.page().body else { panic!() };
    let first = tracks[0].id.clone();
    let Target::List(list) = cards[1].target.clone() else { panic!() };
    go(&mut stage, Action::PlayList { list: list.clone(), shuffle: false });
    stage.wait("çalma", |app| app.phase == Phase::Playing);
    assert_eq!(stage.app.current_track().unwrap().id, first);
    let before = stage.app.queue.len();
    go(&mut stage, Action::EnqueueList { list, next: false });
    stage.wait("ekleme", |app| app.queue.len() > before);
    go(&mut stage, Action::Toggle);
    go(&mut stage, Action::AskClearStats);
    stage.shot("silme");
    drop(stage);

    let mut stage = Stage::new("istatistik-dar", vec2(980.0, 560.0), |s| s.theme = Theme::Light);
    go(&mut stage, Action::Go(Section::Stats));
    stage.shot("hafta");
    go(&mut stage, Action::Period(periods[2]));
    stage.scroll(pos2(700.0, 400.0), 380.0);
    stage.shot("yil-alt");
    go(&mut stage, Action::ClearStats);
    stage.wait("silinme", |app| {
        matches!(&app.page().body, Body::Stats(page) if page.report.as_ref().is_some_and(|r| r.plays == 0))
    });
}

/// Yeni parçalar en küçük pencerede ve açık temada.
#[test]
#[ignore = "internet, ses aygıtı ve TINI_DATA ister"]
fn resim_devam_dar() {
    trial_folder();
    let small = vec2(980.0, 560.0);
    let mut stage = Stage::new("devam-dar", small, |s| (s.theme, s.speed) = (Theme::Light, 1.25));
    let tracks = songs(&mut stage, "tarkan");
    go(&mut stage, Action::PlayAll(tracks, 0));
    stage.wait("ses", |app| app.phase == Phase::Playing);
    go(&mut stage, Action::PlayerPage(true));
    go(&mut stage, Action::Seek(60.0));
    frames(&mut stage, 2.0);
    stage.capture("cubuklar");
    stage.click(pos2(small.x - 290.0, small.y - 38.0), PointerButton::Primary);
    stage.shot("menu");
    let plain = Settings { visualizer: false, ..stage.app.settings.clone() };
    go(&mut stage, Action::Change(plain));
    stage.click(pos2(200.0, 80.0), PointerButton::Primary);
    stage.shot("cubuksuz");
}

/// Kalite yazıları: girişsiz kilitli, Premium'la açık, kullanıcı yüklemesinde sebebi yazıyor.
#[test]
#[ignore = "resim döker"]
fn resim_kalite() {
    trial_folder();
    let mut stage = Stage::new("kalite", DESKTOP, |s| s.theme = Theme::Dark);
    go(&mut stage, Action::Dialog(Some(Panel::Playback)));
    stage.shot("kilitli");
    // Kilitli seçeneğe tıklamak bir şey değiştirmemeli.
    stage.app.settings.high_quality = false;
    stage.click(pos2(700.0, 283.0), PointerButton::Primary);
    assert!(!stage.app.settings.high_quality);
    stage.app.settings.high_quality = true;

    stage.app.account = Account::SignedIn;
    stage.app.premium = Some(true);
    stage.app.profile = Some(Profile { name: "Deneme".into(), ..Profile::default() });
    (stage.app.kbps, stage.app.has_high) = (Some(129), Some(false));
    stage.shot("yukleme");
    (stage.app.kbps, stage.app.has_high) = (Some(257), Some(true));
    stage.shot("yuksek");
    go(&mut stage, Action::Dialog(Some(Panel::Account)));
    stage.shot("hesap");
}

/// Bir karenin arayüzü hesaplama ve çizim süreleri; fare gezinirken.
#[test]
#[ignore = "ölçüm"]
fn kare_sureleri() {
    trial_folder();
    let mut stage = Stage::new("sure", DESKTOP, |s| s.theme = Theme::Dark);
    stage.settle();
    for (name, step) in [("duran fare", 0.0), ("gezen fare", 7.0)] {
        (stage.laid, stage.spent) = (Duration::ZERO, Default::default());
        for i in 0..200 {
            let x = 300.0 + (i as f32 * step) % 800.0;
            stage.point(pos2(x, 150.0 + (i as f32 * step * 0.4) % 450.0));
        }
        let ms = |spent: Duration| spent.as_secs_f64() * 1000.0 / 200.0;
        println!("{name}: arayüz {:.2} ms, çizim {:.2} ms", ms(stage.laid), ms(stage.spent.0));
    }
}

/// Uyanma bölümü: saat, günler, şarkı; menüden seçince de buraya gelinmeli.
#[test]
#[ignore = "internet ve TINI_DATA ister"]
fn resim_uyanma() {
    trial_folder();
    for (name, size, theme) in
        [("uyanma", DESKTOP, Theme::Dark), ("uyanma-dar", vec2(980.0, 560.0), Theme::Light)]
    {
        let mut stage = Stage::new(name, size, |s| (s.theme, s.autoplay) = (theme, false));
        go(&mut stage, Action::Dialog(Some(Panel::Alarm)));
        stage.shot("kapali");
        let left = size.x / 2.0 - 380.0 + 212.0 + 28.0;
        let top = size.y / 2.0 - f32::min(580.0, size.y - 80.0) / 2.0;
        // Saatin ve dakikanın üst okları: 07:30 → 08:35; bir de salı.
        let center = pos2(left + 246.0, top + 74.0 + 18.0 + 59.0 + 62.0);
        stage.click(center + vec2(-52.0, -46.0), PointerButton::Primary);
        stage.click(center + vec2(52.0, -46.0), PointerButton::Primary);
        assert_eq!((stage.app.settings.alarm.minute, stage.app.settings.alarm.on), (8 * 60 + 35, true));
        stage.click(pos2(left + 105.0, center.y + 62.0 + 29.0), PointerButton::Primary);
        stage.shot("sali");
        assert_eq!(stage.app.settings.alarm.days, [false, true, false, false, false, false, false]);
        assert!(stage.app.alarm_text().unwrap().contains("08:35"));
        let track = songs(&mut stage, "tarkan").remove(0);
        go(&mut stage, Action::WakeWith(Wake::Song(track)));
        stage.shot("sarkiyla");
        go(&mut stage, Action::Dialog(None));
        go(&mut stage, Action::Change(Settings::default()));
        go(&mut stage, Action::Volume(0.0));
    }
}

/// Alarm vakti gelince müzik kısık başlayıp açılmalı; ertelenip durdurulabilmeli.
#[test]
#[ignore = "internet, ses aygıtı ve TINI_DATA ister"]
fn alarm_uyandiriyor() {
    trial_folder();
    let mut stage = Stage::new("alarm", DESKTOP, |s| (s.theme, s.autoplay) = (Theme::Dark, false));
    let track = songs(&mut stage, "tarkan").remove(0);
    let set = |stage: &mut Stage, seconds: i64, days: [bool; 7]| {
        let wake = Wake::Song(track.clone());
        let at = crate::stats::now() + seconds;
        stage.app.settings.alarm = Alarm { on: true, volume: 0.0, wake, at, days, ..Alarm::default() };
    };
    // Bir kerelik: çalar, kendini kapatır, pencereyi öne getirir.
    set(&mut stage, 3, [false; 7]);
    frames(&mut stage, 1.0);
    assert_eq!(stage.app.phase, Phase::Idle, "vaktinden önce çaldı");
    stage.wait("alarm", |app| matches!(app.dialog, Some(Dialog::Wake { .. })));
    assert_eq!(stage.app.wish(), Some(crate::shell::Wish::Show));
    stage.wait("müzik", |app| app.phase == Phase::Playing);
    stage.shot("caliyor");
    assert!(!stage.app.settings.alarm.on);
    let dim = stage.app.player.dim();
    assert!((0.001..0.2).contains(&dim), "ses birden açıldı: {dim}");
    go(&mut stage, Action::AnswerAlarm { snooze: true });
    assert_eq!((&stage.app.phase, stage.app.player.dim()), (&Phase::Paused, 1.0));
    let text = stage.app.alarm_text().unwrap();
    assert!(text.contains("dk sonra"), "{text}");
    stage.shot("ertelendi");

    // Her gün: sıradaki güne kurulmalı; müzik çalıyorsa kesilmemeli.
    go(&mut stage, Action::Toggle);
    let place = stage.app.player.position();
    set(&mut stage, 1, [true; 7]);
    stage.wait("alarm", |app| matches!(app.dialog, Some(Dialog::Wake { .. })));
    assert!(stage.app.settings.alarm.on && stage.app.settings.alarm.at > crate::stats::now());
    frames(&mut stage, 0.5);
    assert!(stage.app.player.position() > place && stage.app.phase == Phase::Playing);
    go(&mut stage, Action::AnswerAlarm { snooze: false });
    assert_eq!(stage.app.phase, Phase::Paused);

    // Bilgisayar o sırada uyuyorsa saatler sonra çalmamalı.
    set(&mut stage, -3600, [false; 7]);
    frames(&mut stage, 0.3);
    assert!(stage.app.dialog.is_none() && stage.app.phase == Phase::Paused);
    assert!(!stage.app.settings.alarm.on);
    let sound = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"Media\Alarm01.wav");
    assert!(sound.exists(), "yedek alarm sesi yok");
}

/// Çubuktaki düğmelere basar; hiçbir şey çalmadığı için ses de çıkmaz.
fn bar_buttons(stage: &mut Stage, size: Vec2) {
    let y = size.y - 36.0;
    let (volume, mute) = if size.x >= 1100.0 { (204.0, 270.0) } else { (192.0, 246.0) };
    let press = |stage: &mut Stage, x: f32, y: f32| {
        stage.click(pos2(if x < 0.0 { size.x + x } else { x }, y), PointerButton::Primary);
        stage.point(pos2(size.x / 2.0, 200.0));
    };
    press(stage, -38.0, y);
    assert!(stage.app.player_page);
    press(stage, -38.0, y);
    assert!(!stage.app.player_page);
    press(stage, 300.0, size.y - 5.0); // düğme olmayan yer de sayfayı açar
    assert!(stage.app.player_page);
    press(stage, -38.0, y);

    let ids = |stage: &Stage| stage.app.queue.iter().map(|track| track.id.clone()).collect::<Vec<_>>();
    let before = ids(stage);
    press(stage, -90.0, y);
    let after = ids(stage);
    assert!(before != after && before[0] == after[0] && before.len() == after.len());
    press(stage, -126.0, y);
    assert!(stage.app.settings.repeat != Repeat::Off);
    stage.app.settings.repeat = Repeat::Off;

    stage.app.phase = Phase::Playing;
    press(stage, size.x / 2.0, y);
    assert!(stage.app.phase != Phase::Playing, "çalma düğmesi ortada değil");

    press(stage, -volume, y);
    assert!((stage.app.player.volume() - 0.5).abs() < 0.03, "{}", stage.app.player.volume());
    press(stage, -mute, y);
    assert_eq!(stage.app.player.volume(), 0.0);

    // Açılıştaki gibi: henüz yüklenmemiş şarkıda başka yere atlanabilir.
    (stage.app.scrub, stage.app.phase) = (None, Phase::Idle);
    press(stage, size.x * 0.25, size.y - 72.0);
    let total = f64::from(stage.app.current_track().unwrap().seconds.unwrap());
    let at = stage.app.position() / total;
    assert!((at - 0.25).abs() < 0.01, "{at}");
}

/// Alttaki çubuk her durumda: çalmadan, yalnızca görünüşüne bakmak için.
#[test]
#[ignore = "internet ve TINI_DATA ister"]
fn resim_oynatici() {
    trial_folder();
    let looks = [
        ("oynatici", vec2(1180.0, 740.0), Theme::Dark),
        ("oynatici-acik", vec2(1180.0, 740.0), Theme::Light),
        ("oynatici-dar", vec2(980.0, 560.0), Theme::Dark),
        ("oynatici-genis", vec2(1900.0, 1000.0), Theme::Dark),
    ];
    let mut tracks = Vec::new();
    for (name, size, theme) in looks {
        let mut stage = Stage::new(name, size, |s| (s.theme, s.stats, s.repeat) = (theme, false, Repeat::Off));
        if tracks.is_empty() {
            tracks = songs(&mut stage, "daft punk");
        }
        stage.app.queue = tracks.clone();
        stage.app.queue[0].album = Some(tracks[0].title.clone());
        stage.app.queue[0].rating = Some(Rating::None);
        (stage.app.current, stage.app.phase) = (Some(0), Phase::Playing);
        (stage.app.kbps, stage.app.scrub) = (Some(257), Some(0.67));
        go(&mut stage, Action::Volume(0.6)); // çalan bir şey yok, ses çıkmaz
        stage.shot("calan");
        let play = pos2(size.x / 2.0, size.y - 36.0);
        stage.point(play);
        stage.shot("fare");
        stage.point(pos2(size.x * 0.4, size.y - 72.0));
        stage.shot("cizgi");
        stage.point(pos2(size.x / 2.0, 200.0));
        bar_buttons(&mut stage, size);

        stage.app.scrub = Some(0.67);
        stage.app.phase = Phase::Loading;
        stage.app.queue[0].rating = Some(Rating::Liked);
        stage.app.queue[0].title = "Çok uzun adlı bir şarkı, üstelik canlı kayıt ve yeniden düzenlenmiş (2026)".into();
        stage.app.queue[0].artist = "Birinci sanatçı, ikinci sanatçı ve onların kalabalık orkestrası".into();
        let changed = Settings { speed: 0.85, repeat: Repeat::One, ..stage.app.settings.clone() };
        stage.app.settings = changed;
        go(&mut stage, Action::Sleep(Some(Sleep::after(30))));
        frames(&mut stage, 0.3);
        stage.capture("uzun");

        // Beğeni patlaması: oynatıcı sayfasındaki büyük simge ve çubuktaki.
        stage.app.player_page = true;
        frames(&mut stage, 0.4);
        let id = stage.app.queue[0].id.clone();
        stage.app.look.liked = Some((id, Instant::now() - Duration::from_millis(300)));
        stage.frame();
        stage.capture("begeni");
        stage.app.look.liked = None;
        stage.app.player_page = false;

        stage.app.phase = Phase::Failed("YouTube şu an giriş istiyor".into());
        (stage.app.current, stage.app.kbps) = (Some(tracks.len() - 1), None);
        stage.app.settings.repeat = Repeat::Off;
        frames(&mut stage, 0.3);
        stage.capture("hata");
    }
}

/// Girişsiz çalan şarkı yarıda kesilmemeli; inişini ve hâlini iki saniyede bir yazar.
#[test]
#[ignore = "internet, ses aygıtı ve TINI_DATA ister"]
fn misafir_kesintisiz() {
    trial_folder();
    let mut stage = Stage::new("kesintisiz", DESKTOP, |s| (s.autoplay, s.stats) = (false, false));
    let track = songs(&mut stage, "daft punk instant crush")[0].clone();
    go(&mut stage, Action::Play(track));
    for i in 0..22 {
        frames(&mut stage, 2.0);
        let app = &stage.app;
        let (at, down) = (app.position(), app.player.downloaded());
        println!("{:>2} sn: {at:.1} sn çaldı, %{:.0} indi, {:?}, {:?}", i * 2 + 2, down * 100.0, app.phase, app.kbps);
        assert!(!matches!(app.phase, Phase::Failed(_)), "kesildi");
    }
    assert!(stage.app.position() > 38.0);
}

/// YouTube girişsiz istekleri geri çevirince ne olduğu yazmalı ve kendiliğinden yeni istek
/// atılmamalı. YouTube yerine hep aynı hatayı veren sahte bir yt-dlp konuyor.
#[test]
#[ignore = "internet, TINI_DATA ve içinde sahte yt-dlp ister"]
fn resim_engel() {
    trial_folder();
    let log = crate::session::data_dir().join("yt-dlp/cagri.log");
    let calls = || std::fs::read_to_string(&log).map_or(0, |text| text.lines().count());
    let _ = std::fs::remove_file(&log);
    let mut stage = Stage::new("engel", vec2(1180.0, 740.0), |s| (s.theme, s.stats) = (Theme::Dark, false));
    stage.app.distrust_guest_route(); // kendi girişsiz yolumuz engele takılmayabiliyor
    let tracks = songs(&mut stage, "daft punk");
    stage.app.queue = tracks;
    (stage.app.current, stage.app.phase) = (Some(0), Phase::Idle);
    go(&mut stage, Action::Toggle);
    stage.wait("hata", |app| matches!(app.phase, Phase::Failed(_)));
    let first = calls();
    for y in [200.0, 260.0, 320.0, 380.0] {
        stage.point(pos2(600.0, y));
        frames(&mut stage, 0.6);
    }
    assert_eq!(calls(), first, "engel varken kendiliğinden istek atıldı");
    stage.shot("hata");
    go(&mut stage, Action::Toggle); // kullanıcı isterse yine denenir
    stage.wait("ikinci hata", |app| matches!(app.phase, Phase::Failed(_)));
    assert_eq!(calls(), first + 1);
}

/// Yabancı sözlerin altında Türkçesi çıkmalı, düğmesiyle açılıp kapanmalı.
#[test]
#[ignore = "internet ve TINI_DATA ister; çeviri hakkından biraz harcar"]
fn resim_ceviri() {
    use crate::lyrics::{Line, Lyrics};
    trial_folder();
    for (name, size, theme) in
        [("ceviri", DESKTOP, Theme::Dark), ("ceviri-dar", vec2(980.0, 560.0), Theme::Light)]
    {
        // E-postayı ilk tur dosyaya yazmış oluyor.
        let mut stage = Stage::new(name, size, |s| {
            (s.theme, s.autoplay, s.translate_email) = (theme, false, String::new());
        });
        let track = songs(&mut stage, "tarkan").remove(0);
        go(&mut stage, Action::Play(track));
        stage.wait("ses", |app| app.phase == Phase::Playing);
        go(&mut stage, Action::Toggle);
        go(&mut stage, Action::PlayerPage(true));
        go(&mut stage, Action::Tab(Tab::Lyrics));
        stage.wait("sözler", |app| !matches!(app.lyrics, Lazy::Loading | Lazy::NotAsked));
        // Kendi yazdığımız sözler.
        let text = [
            "The kettle sings before the sun is up",
            "I count the boats that never left the harbour",
            "♪",
            "Every window keeps a little rain, and I keep every window that you opened",
            "The kettle sings before the sun is up",
            "Tomorrow I will paint the kitchen blue",
        ];
        let lines = text.iter().enumerate();
        let lines = lines.map(|(i, text)| Line { start: i as f64 * 4.0, text: (*text).to_owned() });
        let lyrics = Lyrics { lines: lines.collect(), timed: true, source: "Kaynak: deneme".into() };
        stage.app.lyrics = Lazy::Ready(lyrics.clone());
        go(&mut stage, Action::Seek(5.0));
        stage.shot("kapali");
        assert!(matches!(stage.app.translation, Lazy::NotAsked), "istenmeden çevirdi");
        let corner = pos2(size.x - 40.0 - 50.0, size.y - 72.0 - 30.0);
        stage.click(corner, PointerButton::Primary);
        assert!(stage.app.settings.translate, "düğme açmadı");
        stage.wait("çeviri", |app| matches!(app.translation, Lazy::Ready(_) | Lazy::Missing(_)));
        let Lazy::Ready(turkish) = &stage.app.translation else { panic!("çeviri gelmedi") };
        assert_eq!((turkish.len(), turkish[2].as_str()), (6, ""));
        assert!(!turkish[0].is_empty() && turkish[0] == turkish[4]);
        frames(&mut stage, 0.8);
        stage.shot("acik");
        // E-posta değişince yeniden denenmeli, ama ayarlar kapanmadan değil.
        go(&mut stage, Action::Dialog(Some(Panel::Playback)));
        let half = Settings { translate_email: "yarim@".into(), ..stage.app.settings.clone() };
        go(&mut stage, Action::Change(half));
        frames(&mut stage, 0.3);
        assert!(matches!(stage.app.translation, Lazy::NotAsked), "ayarlar kapanmadan çevirdi");
        go(&mut stage, Action::Dialog(None));
        stage.wait("yeniden çeviri", |app| matches!(app.translation, Lazy::Ready(_)));
        stage.app.lyrics = Lazy::Ready(Lyrics { timed: false, ..lyrics });
        stage.shot("zamansiz");
        go(&mut stage, Action::Translate);
        assert!(!stage.app.settings.translate);
        // Türkçe sözlerde düğme de istek de olmamalı.
        let line = Line { start: 0.0, text: "Kapıyı açık bıraktım, rüzgâr girdi".into() };
        stage.app.translation = Lazy::NotAsked;
        stage.app.lyrics = Lazy::Ready(Lyrics { lines: vec![line], timed: true, source: String::new() });
        go(&mut stage, Action::Translate);
        assert!(matches!(stage.app.translation, Lazy::NotAsked));
        go(&mut stage, Action::Translate);
    }
}

/// Tını'nın tek dosya olarak gittiği bilgisayar: yt-dlp ile Node kurulurken basılan şarkı,
/// kurulum bitince kendiliğinden başlamalı. Paketler bilgisayardaki kopyalardan yapılıyor.
#[test]
#[ignore = "internet, kurulu yt-dlp ve Node, TINI_DATA ister"]
fn resim_ilk_acilis() {
    use crate::app::Repair;
    use crate::repair::{Tool, tests::{LOCAL, out_of_reach, publish}};
    let folder = trial_folder();
    for name in ["yt-dlp", "node"] {
        let _ = std::fs::remove_dir_all(folder.join(name));
    }
    let tools = [Tool::YtDlp, Tool::Node];
    let packages = tools.map(|tool| publish(tool, &folder, |_| ()));
    *LOCAL.lock().unwrap() = tools.into_iter().zip(packages.iter().map(out_of_reach)).collect();
    // Bu bilgisayardaki yt-dlp ve Node görünmesin. Süreçte bizden başka test yok.
    unsafe {
        std::env::set_var("PATH", r"C:\Windows\System32");
        std::env::set_var("LOCALAPPDATA", &folder);
    }
    let mut stage = Stage::new("ilk", DESKTOP, |s| (s.theme, s.autoplay) = (Theme::Dark, false));
    let mut tracks = songs(&mut stage, "tarkan");
    let sounds = |app: &App| matches!(app.phase, Phase::Playing | Phase::Failed(_));

    // Girişsiz şarkı bir şey kurulmadan, hemen çalmalı. En üsttekini Tını önden hazırlıyor.
    let start = Instant::now();
    go(&mut stage, Action::Play(tracks.remove(4)));
    while !sounds(&stage.app) && start.elapsed().as_secs() < 30 {
        frames(&mut stage, 0.01);
    }
    println!("ilk açılışta ilk ses {:.2} sn, {:?} kbps", start.elapsed().as_secs_f32(), stage.app.kbps);
    assert_eq!(stage.app.phase, Phase::Playing);
    assert!(start.elapsed().as_secs_f32() < 3.0);
    assert_eq!(stage.app.mending.missing, tools, "eksikler fark edilmedi");
    assert!(matches!(stage.app.mending.state, Repair::Idle) && !stage.app.mending.notice);
    stage.shot("hemen");

    // O yol kapanırsa eksikler kurulmalı. Önce internet yok: ne olduğu yazmalı.
    stage.app.distrust_guest_route();
    go(&mut stage, Action::Play(tracks.remove(4)));
    stage.wait("hata", |app| matches!(app.mending.state, Repair::Failed(_)));
    assert!(stage.app.mending.notice && matches!(stage.app.phase, Phase::Failed(_)));
    stage.shot("yarim");
    // Yeniden denenince şarkı, hazırlık bitince kendiliğinden başlamalı.
    *LOCAL.lock().unwrap() = tools.into_iter().zip(packages).collect();
    let start = Instant::now();
    go(&mut stage, Action::Update);
    go(&mut stage, Action::Toggle);
    assert!(matches!(stage.app.mending.state, Repair::Working(_)));
    stage.shot("iniyor");
    stage.wait("hazırlık", |app| !matches!(app.mending.state, Repair::Working(_)));
    println!("hazırlık {:.1} sn", start.elapsed().as_secs_f32());
    stage.wait("ses", sounds);
    println!("ilk ses {:.1} sn", start.elapsed().as_secs_f32());
    assert_eq!(stage.app.phase, Phase::Playing);
    assert!(tools.iter().all(|tool| tool.own(&folder).is_some()));
    assert!(matches!(stage.app.mending.state, Repair::Idle) && !stage.app.mending.notice);
    assert!(crate::solver::ready().is_some(), "çözücü hazırlanmadı");
    stage.shot("caliyor");
}

/// Şarkılar açılmayınca bildirim çıkmalı, tek düğme yt-dlp'yi yenilemeli. Paketi
/// bilgisayardaki kopyadan kendimiz yapıyoruz.
#[test]
#[ignore = "internet, kurulu yt-dlp ve TINI_DATA ister"]
fn resim_onarim() {
    use crate::app::Repair;
    let folder = trial_folder();
    let own = folder.join("yt-dlp");
    let _ = std::fs::remove_dir_all(&own);
    std::fs::create_dir_all(&own).unwrap();
    let mut stage = Stage::new("onarim", DESKTOP, |s| (s.theme, s.autoplay) = (Theme::Dark, false));
    go(&mut stage, Action::Dialog(Some(Panel::Program)));
    stage.shot("ayar");
    go(&mut stage, Action::Dialog(None));
    let release = crate::repair::tests::publish(crate::repair::Tool::YtDlp, &folder, |_| ());
    stage.app.mending.state = Repair::Found(release.clone());
    stage.app.mending.notice = true;
    stage.shot("bildirim");
    let place = pos2(DESKTOP.x / 2.0 + 310.0 - 44.0 - 8.0 - 54.0, 64.0 + 10.0 + 34.0);
    stage.click(place, PointerButton::Primary);
    assert!(matches!(stage.app.mending.state, Repair::Working(_)), "düğme çalışmadı");
    stage.shot("iniyor");
    stage.wait("kurulum", |app| !matches!(app.mending.state, Repair::Working(_)));
    if let Repair::Failed(e) = &stage.app.mending.state {
        panic!("{e}");
    }
    assert!(own.join("yt-dlp.exe").is_file() && !stage.app.mending.notice);
    assert_eq!(stage.app.mending.version.as_ref(), Some(&release.version));
    assert!(crate::solver::ready().is_some(), "çözücü yeniden hazırlanmadı");
    stage.shot("bitti");
    // Yeni kopyayla şarkı açılmalı.
    let track = songs(&mut stage, "tarkan").remove(0);
    go(&mut stage, Action::Play(track));
    stage.wait("ses", |app| matches!(app.phase, Phase::Playing | Phase::Failed(_)));
    assert_eq!(stage.app.phase, Phase::Playing);

    let mut narrow = Stage::new("onarim-dar", vec2(980.0, 560.0), |s| (s.theme, s.autoplay) = (Theme::Light, false));
    narrow.app.mending.state = Repair::Found(release);
    narrow.app.mending.notice = true;
    narrow.shot("bildirim");
    // Başka bir bilgisayardaki ilk açılış.
    let progress = std::sync::Arc::new(crate::repair::Progress::default());
    progress.expect(63 << 20);
    progress.add(24 << 20);
    narrow.app.mending.missing = vec![crate::repair::Tool::YtDlp, crate::repair::Tool::Node];
    narrow.app.mending.state = Repair::Working(progress);
    narrow.shot("ilk-iniyor");
    narrow.app.mending.state = Repair::Failed("GitHub adresine ulaşılamadı: io: Bilinen böyle bir ana bilgisayar yok".into());
    narrow.shot("ilk-yarim");
}

/// Gerçek pencerede gerçek klip: görüntü yerinde mi, sese uyuyor mu, kapanınca bellek dönüyor mu?
#[test]
#[ignore = "internet ister, kısa süre pencere açar"]
fn klip_penceresi() {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use winit::platform::windows::EventLoopBuilderExtWindows;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let size = vec2(1280.0, 800.0);
    let mut stage = Stage::new("klip", size, |s| s.theme = Theme::Dark);
    let events = winit::event_loop::EventLoop::builder().with_any_thread(true).build().unwrap();
    let attributes = winit::window::Window::default_attributes()
        .with_inner_size(winit::dpi::PhysicalSize::new(1280, 800))
        .with_position(winit::dpi::PhysicalPosition::new(0, 0))
        .with_decorations(false)
        .with_visible(false);
    #[expect(deprecated, reason = "döngüyü çalıştırmadan pencere açmanın tek yolu")]
    let window = std::rc::Rc::new(events.create_window(attributes).unwrap());
    let RawWindowHandle::Win32(handle) = window.window_handle().unwrap().as_raw() else { panic!() };
    let handle = HWND(handle.hwnd.get() as *mut _);
    // SAFETY: pencere bu thread'in. En arkada dursun, odağı almasın.
    unsafe {
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
        SetWindowPos(handle, Some(HWND_BOTTOM), 0, 0, 0, 0, flags).unwrap();
    }
    stage.app.clip.window = Some(handle);
    let context = softbuffer::Context::new(window.clone()).unwrap();
    let mut surface = softbuffer::Surface::new(&context, window.clone()).unwrap();
    surface.resize(1280.try_into().unwrap(), 800.try_into().unwrap()).unwrap();
    let folder = PathBuf::from(std::env::var_os("TINI_RESIM").expect("TINI_RESIM"));
    let mut run = |stage: &mut Stage, seconds: f64, photo: &str| {
        let until = Instant::now() + Duration::from_secs_f64(seconds);
        while Instant::now() < until {
            stage.frame();
            let mut buffer = surface.buffer_mut().unwrap();
            buffer.copy_from_slice(&stage.canvas);
            buffer.present().unwrap();
            // SAFETY: bu thread'in mesajları.
            unsafe {
                let mut message = MSG::default();
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&message);
                }
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        if !photo.is_empty() {
            crate::video::photo(handle, &folder.join(format!("klip-{photo}.png")));
        }
    };
    let memory = |what: &str| println!("bellek, {what}: {:.0} MB", crate::video::memory());

    stage.app.query = "Kenan Doğulu Ara Beni Lütfen".into();
    go(&mut stage, Action::Search);
    go(&mut stage, Action::SearchKind(crate::api::Kind::Songs));
    stage.settle();
    stage.clicks(pos2(600.0, 200.0), 2);
    stage.wait("ses", |app| app.phase == Phase::Playing || matches!(app.phase, Phase::Failed(_)));
    stage.app.apply(Action::PlayerPage(true));
    run(&mut stage, 2.0, "kapak");
    memory("klipsiz");
    let key = |key| {
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }
    };
    stage.events.push(key(egui::Key::V));
    run(&mut stage, 0.3, "yukleniyor");
    let asked = Instant::now();
    while stage.app.clip.player.status() != crate::video::Status::Ready {
        assert!(asked.elapsed() < Duration::from_secs(20), "klip açılmadı");
        run(&mut stage, 0.1, "");
    }
    println!("klip {:.1} sn'de geldi; ses başka videodan: {}", asked.elapsed().as_secs_f32(), stage.app.active_seconds().is_some());
    for _ in 0..6 {
        run(&mut stage, 1.0, "");
        println!("ses {:.2}, klip {:.2}", stage.app.position(), stage.app.clip.player.position());
    }
    run(&mut stage, 0.1, "klip");
    memory("klip açık");
    let apart = stage.app.position() - stage.app.clip.player.position();
    assert!(apart.abs() < 0.1, "klip sesten {apart} sn ayrı");

    stage.app.apply(Action::VideoTheater(true));
    run(&mut stage, 0.6, "genis");
    // Klibin üstüne açılanlar altında kalmamalı.
    stage.point(pos2(742.0, 91.0));
    run(&mut stage, 1.2, "ipucu");
    stage.click(pos2(975.0, 764.0), PointerButton::Primary);
    run(&mut stage, 0.6, "menu");
    stage.events.push(key(egui::Key::Escape));
    stage.point(pos2(640.0, 700.0));
    run(&mut stage, 0.6, "menu-kapali");
    stage.app.apply(Action::Seek(120.0));
    let jumped = Instant::now();
    run(&mut stage, 0.5, "");
    while (stage.app.position() - stage.app.clip.player.position()).abs() > 0.1 || stage.app.phase != Phase::Playing {
        assert!(jumped.elapsed() < Duration::from_secs(12), "klip atlayamadı: {}", stage.app.clip.player.position());
        run(&mut stage, 0.1, "");
    }
    println!("atladıktan {:.1} sn sonra ses {:.2}, klip {:.2}", jumped.elapsed().as_secs_f32(), stage.app.position(), stage.app.clip.player.position());
    run(&mut stage, 0.1, "atlama");
    stage.app.apply(Action::VideoTheater(false));
    stage.app.apply(Action::Toggle);
    run(&mut stage, 1.5, "duruyor");
    let still = stage.app.clip.player.position();
    run(&mut stage, 0.5, "");
    assert!((stage.app.clip.player.position() - still).abs() < 0.05, "ses durdu, klip akıyor");
    stage.app.apply(Action::Toggle);

    stage.app.apply(Action::PlayerPage(false));
    run(&mut stage, 1.0, "sayfa-kapali");
    run(&mut stage, 23.0, "");
    assert_eq!(stage.app.clip.player.status(), crate::video::Status::Empty);
    memory("klip kapandı");
    stage.app.apply(Action::PlayerPage(true));
    run(&mut stage, 5.0, "dondu");
    println!("dönünce ses {:.2}, klip {:.2}", stage.app.position(), stage.app.clip.player.position());
    stage.app.apply(Action::VideoMode(false));
    let back = Instant::now();
    while stage.app.phase != Phase::Playing {
        assert!(back.elapsed() < Duration::from_secs(15), "şarkının kendisine dönülmedi: {:?}", stage.app.phase);
        run(&mut stage, 0.1, "");
    }
    println!("şarkının kendi sesi {:.1} sn'de döndü", back.elapsed().as_secs_f32());
    run(&mut stage, 2.0, "kapatildi");
    memory("klip düğmeden kapatıldı");
}
