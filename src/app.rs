//! Uygulamanın durumu ve kuralları. Çizim `ui` klasöründe.
//!
//! Akış tek yönlü: çizim `Action` üretir, arka plan işleri `Msg` gönderir, ikisi de
//! burada işlenir. Durumu yalnızca arayüz thread'i değiştirdiği için kilit gerekmez.

use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use egui::Color32;

use crate::api::{
    Addition, ApiError, Choice, Client, Details, Extras, Fields, Kind, Playlist, PlaylistPage,
    Profile, Rating, Station, Suggestion, Track,
};
use crate::covers::{Covers, Key, Picture};
use crate::discord::{self, Discord};
use crate::equalizer::{self, Gains};
use crate::feed::{Feed, Items, Link, Shelf, Target};
use crate::links;
use crate::login::{self, Keeper};
use crate::lyrics::Lyrics;
use crate::media::{Button, MediaKeys};
use crate::memory::{self, Memory};
use crate::player::{self, Event, Player, Speaker};
use crate::resolver::{self, Source, StreamInfo};
use crate::session::{self, Session};
use crate::settings::{Repeat, Settings};
use crate::shell::{Graphics, Screen, Wish};
use crate::stats::{self, Period, Play};
use crate::alarm::Wake;
use crate::tray::{Press, Tray};
use crate::translate::{self, Translation};
use crate::repair::{self, Release, Tool};
use crate::{autostart, fonts, mixes, solver, theme, ui};

mod library;
mod listening;
mod mending;
mod renewing;
mod route;
mod waking;

pub use library::{AddTo, ListForm, address};
use library::{Undo, move_item};
use listening::Listening;
use mending::Mending;
pub(crate) use mending::Repair;
pub(crate) use renewing::Renewal;
use renewing::Renewing;
use route::Route;
use waking::Waking;
pub use listening::{SLEEP_MINUTES, Sleep, StatsPage};

/// Soldaki menünün ana maddeleri.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Section {
    Home,
    Explore,
    Library,
    History,
    /// Kendi sayfamız; YouTube'dan gelmiyor.
    Stats,
}

impl Section {
    pub fn id(self) -> &'static str {
        match self {
            Self::Home => "FEmusic_home",
            Self::Explore => "FEmusic_explore",
            Self::Library => "FEmusic_liked_playlists",
            Self::History => "FEmusic_history",
            Self::Stats => "",
        }
    }
}

/// Oynatıcı sayfasının sekmeleri.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tab {
    Queue,
    Lyrics,
    Related,
}

/// Ayar penceresinin bölümleri.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Panel {
    Look,
    Playback,
    Sound,
    Tempo,
    Alarm,
    Program,
    Performance,
    Account,
    About,
}

/// Üstte açılan pencere.
pub enum Dialog {
    Settings(Panel),
    AddTo(AddTo),
    List(ListForm),
    DeleteList(Playlist),
    ClearStats,
    /// Alarm çalıyor; değeri vakti.
    Wake { clock: String },
    /// Şarkının jeneriği, sanatçının hayatı gibi okunacak şeyler: başlık ve altındaki yazı.
    Text { number: u64, title: String, parts: Lazy<Vec<(String, String)>> },
}

/// Kullanıcının arayüzde yaptığı şeyler.
pub enum Action {
    Search,
    SearchFor(String),
    SearchKind(Kind),
    /// Arama kutusundaki yazı değişti; öneri getir.
    Suggest(String),
    /// Tek bir şarkı; ardından benzerleri gelir.
    Play(Track),
    /// Bir listeyi, sayfasını açmadan çal.
    PlayList { list: Playlist, shuffle: bool },
    /// Açık sayfadaki listeyi bu şarkıdan başlayarak çal.
    PlayPage { index: usize, shuffle: bool },
    /// Bir rafın tamamını bu şarkıdan başlayarak çal.
    PlayAll(Vec<Track>, usize),
    /// YouTube'un hazır çalma sırası (sanatçı radyosu gibi).
    PlayStation(String),
    /// Radyonun havasını değiştir.
    Tune(usize),
    /// Bu şarkıdan radyo başlat; otomatik çalma kapalı olsa da.
    Radio(Track),
    PlayNext(Track),
    Enqueue(Track),
    /// Bütün listeyi sıraya koy; `next` ise hemen sonraya.
    EnqueueList { list: Playlist, next: bool },
    Jump(usize),
    Remove(usize),
    /// Sıradaki şarkıyı `to` yerindekinin önüne taşı.
    Move { from: usize, to: usize },
    /// Çalan şarkıdan sonrasını boşalt.
    ClearQueue,
    Toggle,
    Next,
    Previous,
    Seek(f64),
    Volume(f32),
    Mute,
    Shuffle,
    Rate(Track, Rating),
    /// Şarkıyı kitaplığa ekle ya da çıkar.
    Save(Track),
    /// Açık albüm ya da listeyi kitaplığa ekle ya da çıkar.
    SaveList,
    Subscribe,
    /// Listeye ekleme penceresini aç.
    AddTo(String, Addition),
    /// O penceredeki listelerden biri.
    Choose(usize),
    NewList(Option<Addition>),
    EditList,
    SubmitForm,
    AskDelete,
    DeleteList,
    /// Açık (bizim olan) listeden bir satırı çıkar ya da taşı.
    RemoveFromPage(usize),
    MoveInPage { from: usize, to: usize },
    ForgetPlay(Track),
    Credits(Track),
    Read { title: String, text: String },
    /// Panoya kopyala.
    CopyLink(String),
    Go(Section),
    Open(Target),
    /// Sayfanın üstündeki süzgeçlerden biri; seçili olana basılırsa süzgeç kalkar.
    Chip(usize),
    /// Sayfanın sonuna yaklaşıldı.
    More,
    Reload,
    Back,
    PlayerPage(bool),
    Tab(Tab),
    Dialog(Option<Panel>),
    Change(Settings),
    /// Windows açılınca başlasın mı?
    Autostart(bool),
    Sleep(Option<Sleep>),
    /// yt-dlp'nin yenisi varsa kur, bilinmiyorsa bak.
    Update,
    HideRepair,
    /// Tını'nın yeni sürümü: hazırsa yeniden başlat, değilse ara.
    Renew,
    HideRenewal,
    /// Tarayıcıda aç.
    Browse(&'static str),
    /// Sözlerin Türkçesini göster ya da gizle.
    Translate,
    /// Sabah bununla uyandır.
    WakeWith(Wake),
    /// Çalan alarmı durdur ya da ertele.
    AnswerAlarm { snooze: bool },
    /// İstatistik sayfasının dönemi.
    Period(Period),
    AskClearStats,
    ClearStats,
    /// Ekolayzırın bandı sürükleniyor; ayar dosyası her adımda yazılmasın.
    Equalizer(Gains),
    SignIn,
    #[cfg(target_os = "macos")]
    SignInWithBrave,
    SignOut,
    #[cfg(target_os = "macos")]
    VideoMode(bool),
    #[cfg(target_os = "macos")]
    VideoTheater(bool),
    #[cfg(target_os = "macos")]
    RetryVideo,
    /// Kullanıcı buna tıklayacak gibi duruyor; adresini şimdiden buldur.
    Hint(String),
}

/// Arka plan thread'lerinden gelen sonuçlar. Sayılar ait oldukları sayfanın numarası,
/// yazılar şarkının kimliği; o sırada başka yere geçildiyse sonuç atılır.
enum Msg {
    Found(u64, Result<Feed, ApiError>),
    MoreFound(u64, Result<Feed, ApiError>),
    Suggested(String, Result<Vec<Suggestion>, ApiError>),
    Feed(u64, Result<Feed, ApiError>),
    MoreShelves(u64, Result<Feed, ApiError>),
    Page(u64, Result<PlaylistPage, ApiError>),
    Station(u64, Result<Extras, ApiError>),
    Radio(String, Result<Extras, ApiError>),
    Extras(String, Result<Extras, ApiError>),
    Lyrics(String, Result<Option<Lyrics>, ApiError>),
    Related(String, Result<Feed, ApiError>),
    Translation(String, Result<Translation, String>),
    /// Radyonun yeni havasındaki şarkılar.
    Tuned(String, Result<Extras, ApiError>),
    Enqueued(bool, Result<Vec<Track>, ApiError>),
    /// Hesaptaki bir değişikliği sunucu kabul etmedi.
    Refused(Undo, ApiError),
    Choices(u64, Result<Vec<Choice>, ApiError>),
    Credits(u64, Result<Vec<(String, String)>, ApiError>),
    FormSent(u64, Fields, Result<String, ApiError>),
    ListDeleted(Playlist, Result<(), ApiError>),
    ListChanged(String),
    /// Geçmişe işlendi mi?
    Noted(Result<(), ApiError>),
    Media(Button),
    /// Saatin yanındaki simgeden gelen istek.
    Tray(Press),
    Discord(discord::Status),
    /// YouTube'un adreslerini kendimiz çözebiliyoruz artık.
    SolverReady,
    Stats(u64, Vec<Play>),
    Speakers(Vec<Speaker>),
    Mixes(Option<Shelf>),
    SignInEnded(Result<Session, String>),
    Library(Result<Vec<Playlist>, ApiError>),
    Profile(Result<Profile, ApiError>),
    Premium(Option<bool>),
    /// Şarkı, aramaya hangi yoldan başlandığı ve sonucu.
    Resolved(String, Source, Result<StreamInfo, String>),
    Release { trouble: bool, version: Option<String>, release: Result<Release, String> },
    LookForVersion,
    /// Kullanıcı mı sordu ve bulunan yeni sürüm.
    Version(bool, Result<Option<Release>, String>),
    /// Yeni sürüm yerine kondu.
    Renewed(Result<String, String>),
    Repaired(Result<String, String>),
    /// Şarkı açmak için gereken bu programlar bilgisayarda yok.
    Missing(Vec<Tool>),
    SetUp(Result<(), String>),
    Cover(Key, Picture),
    Player(u64, Event),
    #[cfg(target_os = "macos")]
    Video(String, Result<crate::video::ResolvedVideo, String>),
    #[cfg(target_os = "macos")]
    VideoChecked(String, Result<crate::video::ResolvedVideo, String>),
}

/// Mesajı gönderir ve uyuyan arayüzü uyandırır.
#[derive(Clone)]
struct Outbox {
    tx: Sender<Msg>,
    ctx: egui::Context,
}

impl Outbox {
    fn send(&self, msg: Msg) {
        let _ = self.tx.send(msg);
        self.ctx.request_repaint();
    }

    /// İşi yeni bir thread'de yapar, sonucunu mesaj olarak gönderir.
    fn run(&self, job: impl FnOnce() -> Msg + Send + 'static) {
        let outbox = self.clone();
        thread::spawn(move || outbox.send(job()));
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Idle,
    Loading,
    Playing,
    Paused,
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Account {
    SignedOut,
    SigningIn,
    SignedIn,
}

/// Ortada açık olan sayfa. Geri tuşu bir öncekine döner.
pub struct Page {
    pub number: u64,
    pub loading: bool,
    pub error: Option<String>,
    pub body: Body,
}

pub enum Body {
    Feed {
        link: Link,
        feed: Feed,
        /// Seçili süzgeç.
        chip: Option<usize>,
    },
    List {
        list: Playlist,
        details: Details,
        tracks: Vec<Track>,
        alive: Alive,
    },
    Search {
        query: String,
        kind: Kind,
        feed: Feed,
    },
    Stats(StatsPage),
}

/// Arama kutusunun önerileri. Aynı anda tek istek yürür; o sırada yazılanlardan yalnızca
/// sonuncusu sorulur.
#[derive(Default)]
pub struct Suggestions {
    pub list: Vec<Suggestion>,
    /// Listenin ait olduğu yazı.
    list_for: String,
    asked: Option<String>,
    waiting: Option<String>,
    /// Enter'a basılmış bağlantı; içinde ne olduğu öğrenilince açılacak.
    opening: Option<String>,
}

impl Suggestions {
    /// Yapıştırılan bağlantıya bakılıyor mu?
    pub fn is_reading_link(&self) -> bool {
        self.opening.is_some() || self.asked.as_deref().is_some_and(links::is_link)
    }
}

impl From<&Suggestion> for Action {
    fn from(suggestion: &Suggestion) -> Self {
        match suggestion {
            Suggestion::Query { text, .. } => Self::SearchFor(text.clone()),
            Suggestion::Card(card) => match &card.target {
                Target::Song(track) => Self::Play(track.clone()),
                target => Self::Open(target.clone()),
            },
        }
    }
}

/// Listenin sayfalarını indiren thread, bunun bir kopyası durduğu sürece devam eder.
type Alive = Arc<()>;

/// Sıranın doldurulduğu liste. Sonradan inen sayfaları sıraya da eklenir.
struct QueueSource {
    number: u64,
    _alive: Option<Alive>,
    /// İlk sayfası gelince çalmaya başlanacaksa; değeri "karıştırarak mı?".
    start: Option<bool>,
}

/// Çalan şarkıya bağlı, istenince yüklenen şeyler.
#[derive(Default)]
pub enum Lazy<T> {
    #[default]
    NotAsked,
    Loading,
    Ready(T),
    /// Yok ya da alınamadı.
    Missing(String),
}

enum Address {
    Pending,
    Ready(StreamInfo),
}

pub struct App {
    pub(crate) query: String,
    pub(crate) focus_search: bool,
    /// En altta hep ana sayfa durur.
    pub(crate) pages: Vec<Page>,
    pub(crate) queue: Vec<Track>,
    pub(crate) current: Option<usize>,
    pub(crate) phase: Phase,
    pub(crate) player: Player,
    pub(crate) covers: Covers,
    /// Kullanıcı ilerleme çubuğunu sürüklüyorsa bulunduğu oran.
    pub(crate) scrub: Option<f32>,
    pub(crate) account: Account,
    pub(crate) profile: Option<Profile>,
    pub(crate) playlists: Vec<Playlist>,
    pub(crate) library_loading: bool,
    pub(crate) library_error: Option<String>,
    /// Çalan ses akışının kalitesi.
    pub(crate) kbps: Option<u32>,
    /// Çalan şarkının 256 kbps'i var mı?
    pub(crate) has_high: Option<bool>,
    pub(crate) premium: Option<bool>,
    pub(crate) settings: Settings,
    /// Bağlı ses çıkışları; Ayarlar > Ses açılınca sorulur.
    pub(crate) speakers: Vec<Speaker>,
    /// Seçilen çıkış bağlı değilken bir kez haber verildi mi?
    astray: bool,
    pub(crate) graphics: Graphics,
    pub(crate) player_page: bool,
    #[cfg(target_os = "macos")]
    pub(crate) video_mode: bool,
    #[cfg(target_os = "macos")]
    pub(crate) video_theater: bool,
    #[cfg(target_os = "macos")]
    pub(crate) video_state: Lazy<crate::video::ResolvedVideo>,
    #[cfg(target_os = "macos")]
    pub(crate) video_availability: crate::video::Availability,
    #[cfg(target_os = "macos")]
    video_prefetched: Option<crate::video::ResolvedVideo>,
    #[cfg(target_os = "macos")]
    pub(crate) video_player: crate::video::VideoPlayer,
    #[cfg(target_os = "macos")]
    pub(crate) video_rect: Option<egui::Rect>,
    #[cfg(target_os = "macos")]
    video_clip_id: Option<String>,
    #[cfg(target_os = "macos")]
    video_clip_seconds: Option<u32>,
    pub(crate) tab: Tab,
    pub(crate) dialog: Option<Dialog>,
    pub(crate) suggestions: Suggestions,
    pub(crate) extras: Option<Extras>,
    /// `extras`, `lyrics` ve `related` hangi şarkıya ait?
    extras_for: Option<String>,
    pub(crate) lyrics: Lazy<Lyrics>,
    /// Sözlerin satır satır Türkçesi; yalnızca istenirse.
    pub(crate) translation: Lazy<Vec<String>>,
    pub(crate) related: Lazy<Feed>,
    /// Çalan radyonun seçilebilen havaları ve seçili olan.
    pub(crate) stations: Vec<Station>,
    pub(crate) station: usize,
    /// Son çalınan neden geçmişe işlenemedi?
    pub(crate) history_error: Option<String>,
    /// Alt köşede birkaç saniye görünen yazı.
    pub(crate) toast: Option<(String, Instant)>,
    pub(crate) look: ui::Look,
    /// İstatistiklerden hazırlanan karışıklar; ana sayfada ve istatistiklerde.
    pub(crate) mixes: Option<Shelf>,

    client: Client,
    outbox: Outbox,
    inbox: Receiver<Msg>,
    last_number: u64,
    queue_from: Option<QueueSource>,
    /// Benzerleri istenen (ya da eklenen) son şarkı; aynısı için iki kez sorulmasın.
    radio_for: Option<String>,
    addresses: HashMap<String, Address>,
    /// Tahminle aranan şarkı. Bilgisayarı yormamak için aynı anda tek tahmin yürür…
    guessing: Option<String>,
    /// …ve bu sırada en son istenen, bitince sıraya girer.
    next_guess: Option<String>,
    last_hint: Option<String>,
    volume_before_mute: f32,
    media: Option<MediaKeys>,
    tray: Option<Tray>,
    discord: Option<Discord>,
    pub(crate) discord_status: discord::Status,
    /// Pencereden istediğimiz şey; `shell` her kareden sonra alıyor.
    wish: Option<Wish>,
    /// Motora verdiğimiz sıradaki şarkı ve yüklemesinin numarası: çalan biterken ona
    /// yumuşakça geçilecek.
    lined_up: Option<(String, u64)>,
    /// Windows'a en son bildirdiğimiz şarkı ve çalıp çalmadığı.
    announced: Option<(String, bool)>,
    /// Geçmişe işlenen son yükleme.
    noted: u64,
    loaded: u64,
    /// Çalan adresin geldiği yol. Çalışmazsa bir sonrakini deneriz.
    source: Source,
    /// Şarkı yüklenince bu saniyeden başlayacak.
    resume_at: Option<f64>,
    /// Sıradaki yükleme yeni bir çalma değil, yarıda kalanın devamı.
    continues: bool,
    listening: Option<Listening>,
    memory: Memory,
    /// Hatırlanacak bir şey değişmiş olabilir.
    changed: bool,
    remembered_at: Instant,
    /// Diskteki ayarlar.
    saved: Settings,
    window: Option<memory::Window>,
    pub(crate) sleep: Option<Sleep>,
    waking: Waking,
    pub(crate) mending: Mending,
    pub(crate) renewing: Renewing,
    route: Route,
    pub(crate) autostart: bool,
}

impl App {
    pub fn new(ctx: &egui::Context, query: String) -> Self {
        fonts::install(ctx);
        theme::install(ctx);
        let settings = Settings::load();
        let (tx, inbox) = mpsc::channel();
        let outbox = Outbox { tx, ctx: ctx.clone() };
        let agent = crate::http_agent();
        let login = Arc::new(Keeper::new(Session::load()));
        let signed_in = login.current().is_some();
        let for_solver = agent.clone();
        outbox.run(move || {
            let data = session::data_dir();
            repair::tidy(&data);
            let missing = repair::missing(&data);
            if !signed_in || !missing.is_empty() {
                return Msg::Missing(missing);
            }
            solver::prepare(&for_solver);
            Msg::SolverReady
        });
        let saved = settings.clone();
        autostart::follow_program();
        let (memory, queue, place) = Memory::open(session::data_dir());
        let account = if signed_in { Account::SignedIn } else { Account::SignedOut };

        let to_ui = outbox.clone();
        let mut player = Player::new(agent.clone(), move |generation, event| {
            to_ui.send(Msg::Player(generation, event));
        });
        player.set_volume(settings.volume);
        player.set_equalizer(&bands(&settings));
        player.set_shape(settings.tempo(), settings.level);
        player.set_speaker(settings.speaker.as_ref().map(|speaker| speaker.id.clone()));
        let to_ui = outbox.clone();
        let covers = Covers::new(agent.clone(), move |key, picture| {
            to_ui.send(Msg::Cover(key, picture));
        });

        let mut app = Self {
            query,
            focus_search: false,
            pages: Vec::new(),
            queue: Vec::new(),
            current: None,
            phase: Phase::Idle,
            player,
            covers,
            scrub: None,
            account,
            profile: None,
            playlists: Vec::new(),
            library_loading: false,
            library_error: None,
            kbps: None,
            has_high: None,
            premium: None,
            client: Client::new(agent, login, settings.high_quality),
            volume_before_mute: if settings.volume > 0.0 { settings.volume } else { 0.5 },
            settings,
            speakers: Vec::new(),
            astray: false,
            graphics: Graphics::Cpu,
            player_page: false,
            #[cfg(target_os = "macos")]
            video_mode: false,
            #[cfg(target_os = "macos")]
            video_theater: false,
            #[cfg(target_os = "macos")]
            video_state: Lazy::NotAsked,
            #[cfg(target_os = "macos")]
            video_availability: crate::video::Availability::Unknown,
            #[cfg(target_os = "macos")]
            video_prefetched: None,
            #[cfg(target_os = "macos")]
            video_player: crate::video::VideoPlayer::default(),
            #[cfg(target_os = "macos")]
            video_rect: None,
            #[cfg(target_os = "macos")]
            video_clip_id: None,
            #[cfg(target_os = "macos")]
            video_clip_seconds: None,
            tab: Tab::Queue,
            dialog: None,
            suggestions: Suggestions::default(),
            extras: None,
            extras_for: None,
            lyrics: Lazy::NotAsked,
            translation: Lazy::NotAsked,
            related: Lazy::NotAsked,
            stations: Vec::new(),
            station: 0,
            history_error: None,
            toast: None,
            look: ui::Look::default(),
            mixes: None,
            outbox,
            inbox,
            last_number: 0,
            queue_from: None,
            radio_for: None,
            addresses: HashMap::new(),
            guessing: None,
            next_guess: None,
            last_hint: None,
            media: None,
            tray: None,
            discord: None,
            discord_status: discord::Status::Searching,
            wish: None,
            lined_up: None,
            announced: None,
            noted: 0,
            loaded: 0,
            source: Source::Direct,
            resume_at: None,
            continues: false,
            listening: None,
            memory,
            changed: false,
            remembered_at: Instant::now(),
            saved,
            window: place.window,
            sleep: None,
            waking: Waking::default(),
            mending: Mending::default(),
            renewing: Renewing::default(),
            route: Route::default(),
            autostart: autostart::is_on(),
        };
        renewing::keep_looking(app.outbox.clone());
        app.restore(queue, place);
        app.open_feed(Link::new(Section::Home.id()));
        app.search();
        app.load_account();
        app.refresh_mixes();
        app
    }

    pub(crate) fn current_track(&self) -> Option<&Track> {
        self.queue.get(self.current?)
    }

    pub(crate) fn page(&self) -> &Page {
        self.pages.last().expect("ana sayfa hep açık")
    }

    /// Soldaki menüde hangi madde yansın?
    pub(crate) fn section(&self) -> Option<Section> {
        let link = match &self.page().body {
            Body::Feed { link, .. } => link,
            Body::Stats(_) => return Some(Section::Stats),
            _ => return None,
        };
        if is_library(link) {
            return Some(Section::Library);
        }
        [Section::Home, Section::Explore, Section::History]
            .into_iter()
            .find(|section| section.id() == link.id)
    }

    pub(crate) fn has_next(&self) -> bool {
        self.next_index().is_some()
    }

    pub(crate) fn apply(&mut self, action: Action) {
        self.changed |= !matches!(action, Action::Hint(_));
        self.touched();
        match action {
            Action::Search => self.search(),
            Action::SearchFor(query) => {
                self.query = query;
                self.search();
            }
            Action::SearchKind(kind) => self.search_kind(kind),
            Action::Suggest(text) => self.suggest(text),
            Action::Play(track) => self.play_alone(track),
            Action::Radio(track) => {
                self.play_alone(track);
                self.extend_queue(true);
            }
            Action::PlayList { list, shuffle } => {
                let number = self.new_number();
                let alive = self.load_list(number, list.id);
                self.queue_from =
                    Some(QueueSource { number, _alive: Some(alive), start: Some(shuffle) });
            }
            Action::PlayPage { index, shuffle } => self.play_page(index, shuffle),
            Action::PlayAll(tracks, index) => {
                let same = tracks.get(index).is_some_and(|track| self.is_current(&track.id));
                if same && matches!(self.phase, Phase::Playing | Phase::Paused) {
                    return self.toggle();
                }
                self.queue_from = None;
                self.start_queue(tracks, index, false);
            }
            Action::Tune(index) => self.tune(index),
            Action::PlayStation(list) => {
                let number = self.new_number();
                self.queue_from = Some(QueueSource { number, _alive: None, start: Some(false) });
                let client = self.client.clone();
                self.outbox.run(move || Msg::Station(number, client.extras(None, Some(&list))));
            }
            Action::PlayNext(track) => {
                let at = self.current.map_or(self.queue.len(), |i| i + 1);
                self.queue.insert(at, track);
                self.say("Sırada bu çalacak");
                self.prepare_next();
            }
            Action::Enqueue(track) => {
                self.queue.push(track);
                self.say("Sıraya eklendi");
                self.prepare_next();
            }
            Action::EnqueueList { list, next } => {
                self.say("Sıraya ekleniyor…");
                let client = self.client.clone();
                self.outbox.run(move || match mixes::is_mix(&list.id) {
                    true => Msg::Enqueued(next, Ok(mix(&list.id))),
                    false => Msg::Enqueued(next, client.whole_playlist(&list.id)),
                });
            }
            Action::Jump(index) => self.play(index),
            Action::Remove(index) => self.remove(index),
            Action::Move { from, to } => self.move_in_queue(from, to),
            Action::ClearQueue => {
                self.queue.truncate(self.current.map_or(0, |i| i + 1));
                self.queue_from = None; // yolda olan sayfalar geri doldurmasın
                self.radio_for = self.current_track().map(|track| track.id.clone());
                self.stations.clear();
            }
            Action::Toggle => self.toggle(),
            Action::Next => {
                if let Some(next) = self.next_index() {
                    self.play(next);
                }
            }
            Action::Previous => match self.current {
                Some(i) if i > 0 && self.position() < 3.0 => self.play(i - 1),
                Some(_) => self.apply(Action::Seek(0.0)),
                None => {}
            },
            Action::Seek(secs) => {
                #[cfg(target_os = "macos")]
                self.video_player.seek(secs);
                match self.phase {
                    Phase::Playing | Phase::Paused => self.player.seek(secs),
                    Phase::Idle if self.current.is_some() => self.resume_at = Some(secs),
                    _ => {}
                }
            }
            Action::Volume(volume) => {
                self.settings.volume = volume;
                self.player.set_volume(volume);
            }
            Action::Mute => {
                let volume = self.player.volume();
                if volume > 0.0 {
                    self.volume_before_mute = volume;
                }
                let volume = if volume > 0.0 { 0.0 } else { self.volume_before_mute };
                self.apply(Action::Volume(volume));
            }
            Action::Shuffle => {
                let next = self.current.map_or(0, |i| i + 1).min(self.queue.len());
                shuffle(&mut self.queue[next..]);
                self.prepare_next();
            }
            Action::Rate(track, rating) => self.rate(&track, rating),
            Action::Save(track) => self.save_track(&track),
            Action::SaveList => self.save_list(),
            Action::Subscribe => self.subscribe(),
            Action::AddTo(title, what) => self.open_add_to(title, what),
            Action::Choose(index) => self.choose(index),
            Action::NewList(what) => self.new_list(what),
            Action::EditList => self.edit_list(),
            Action::SubmitForm => self.submit_form(),
            Action::AskDelete => self.ask_delete(),
            Action::DeleteList => self.delete_list(),
            Action::RemoveFromPage(index) => self.remove_from_page(index),
            Action::MoveInPage { from, to } => self.move_in_page(from, to),
            Action::ForgetPlay(track) => self.forget_play(&track),
            Action::Credits(track) => self.open_credits(&track),
            Action::Read { title, text } => {
                let parts = Lazy::Ready(vec![(String::new(), text)]);
                self.dialog = Some(Dialog::Text { number: 0, title, parts });
            }
            Action::CopyLink(address) => {
                self.outbox.ctx.copy_text(address);
                self.say("Bağlantı kopyalandı");
            }
            Action::Go(section) => self.go(section),
            Action::Open(Target::Results(kind)) => self.search_kind(kind),
            Action::Open(target) => {
                self.player_page = false;
                match target {
                    Target::Results(_) => {}
                    Target::Song(track) => self.play_alone(track),
                    Target::List(list) => self.open_list(list),
                    Target::Page(link) => self.open_feed(link),
                }
            }
            Action::Chip(index) => self.choose_chip(index),
            Action::More => self.more(),
            Action::Reload => self.reload(),
            Action::Back => self.back(),
            Action::PlayerPage(open) => {
                self.player_page = open && self.current.is_some();
                if self.player_page && self.phase == Phase::Idle {
                    self.load_extras(); // geçen seferden kalan şarkının sözleri de gelsin
                }
                self.load_tab();
                #[cfg(target_os = "macos")]
                if self.player_page {
                    self.check_video_availability();
                    if self.video_mode {
                        self.load_video();
                    }
                }
            }
            Action::Tab(tab) => {
                self.tab = tab;
                self.load_tab();
            }
            Action::Dialog(panel) => {
                // Görev Yöneticisi'nden de değiştirilebiliyor.
                self.autostart = autostart::is_on();
                if panel == Some(Panel::Sound) {
                    self.outbox.run(|| Msg::Speakers(player::speakers()));
                }
                self.open_settings(panel);
            }
            Action::Change(settings) => self.change_settings(settings),
            Action::Autostart(on) => {
                if let Err(e) = autostart::set(on) {
                    self.say(&format!("Windows ayarı değiştirilemedi: {e}"));
                }
                self.autostart = autostart::is_on();
            }
            Action::Sleep(sleep) => self.set_sleep(sleep),
            Action::Update => self.update(),
            Action::HideRepair => self.mending.notice = false,
            Action::Renew => self.renew(),
            Action::HideRenewal => (self.renewing.notice, self.renewing.installed) = (false, false),
            Action::Browse(address) => crate::shell::browse(address),
            Action::Translate => self.toggle_translation(),
            Action::WakeWith(wake) => self.wake_with(wake),
            Action::AnswerAlarm { snooze } => self.answer_alarm(snooze),
            Action::Period(period) => self.choose_period(period),
            Action::AskClearStats => self.dialog = Some(Dialog::ClearStats),
            Action::ClearStats => self.clear_stats(),
            Action::Equalizer(gains) => {
                (self.settings.equalizer, self.settings.bands) = (true, gains);
                self.player.set_equalizer(&gains);
            }
            Action::SignIn => self.sign_in(login::open_window),
            #[cfg(target_os = "macos")]
            Action::SignInWithBrave => self.sign_in(crate::brave::sign_in),
            Action::SignOut => self.sign_out(),
            #[cfg(target_os = "macos")]
            Action::VideoMode(on) => self.set_video_mode(on),
            #[cfg(target_os = "macos")]
            Action::VideoTheater(on) => self.video_theater = on && self.video_mode,
            #[cfg(target_os = "macos")]
            Action::RetryVideo => {
                self.video_player.stop();
                self.video_state = Lazy::NotAsked;
                self.load_video();
            }
            Action::Hint(id) => self.hint(id),
        }
    }

    fn receive(&mut self, msg: Msg) {
        self.changed |= !matches!(msg, Msg::Cover(..) | Msg::Suggested(..) | Msg::Discord(_));
        match msg {
            Msg::Found(number, outcome) => {
                let Some((page, outcome)) = self.answer(number, outcome) else { return };
                if let (Body::Search { feed, .. }, Some(found)) = (&mut page.body, outcome) {
                    *feed = found;
                    if let Some(first) = first_song(feed) {
                        self.hint(first);
                    }
                }
            }
            Msg::MoreFound(number, outcome) => {
                let Some((page, outcome)) = self.answer(number, outcome) else { return };
                if let (Body::Search { feed, .. }, Some(more)) = (&mut page.body, outcome) {
                    feed.append(more);
                }
            }
            Msg::Suggested(text, outcome) => {
                self.suggestions.asked = None;
                let opening = self.suggestions.opening.take_if(|link| *link == text).is_some();
                // Kutu boşaltıldıysa ya da yazı değiştiyse eskisi görünmesin.
                if text == self.query.trim() {
                    match outcome {
                        Err(e) if opening => self.say(&e.to_string()),
                        found => self.suggestions.list = found.unwrap_or_default(),
                    }
                    self.suggestions.list_for = text;
                    if opening {
                        self.open_first_suggestion();
                    } else if let Some(song) = self.pasted_song() {
                        self.hint(song);
                    }
                }
                if let Some(next) = self.suggestions.waiting.take() {
                    self.suggest(next);
                }
            }
            Msg::Feed(number, outcome) => {
                let Some((page, outcome)) = self.answer(number, outcome) else { return };
                if let (Body::Feed { feed, .. }, Some(mut found)) = (&mut page.body, outcome) {
                    if !feed.chips.is_empty() {
                        // Süzülmüş sayfada düğmelerin sırası değişiyor; yerleri oynamasın.
                        found.chips = std::mem::take(&mut feed.chips);
                    }
                    *feed = found;
                }
            }
            Msg::MoreShelves(number, outcome) => {
                let Some((page, outcome)) = self.answer(number, outcome) else { return };
                if let (Body::Feed { feed, .. }, Some(more)) = (&mut page.body, outcome) {
                    feed.append(more);
                }
            }
            Msg::Page(number, outcome) => self.receive_tracks(number, outcome),
            Msg::Station(number, outcome) => match outcome {
                Ok(extras) => {
                    let page = PlaylistPage { tracks: extras.tracks, ..PlaylistPage::default() };
                    self.receive_tracks(number, Ok(page));
                    if self.queue_from.as_ref().is_some_and(|from| from.number == number) {
                        (self.stations, self.station) = (extras.stations, 0);
                    }
                }
                Err(e) => self.receive_tracks(number, Err(e)),
            },
            Msg::Radio(id, outcome) if self.radio_for.as_ref() == Some(&id) => match outcome {
                Ok(extras) => {
                    let known = |track: &Track| self.queue.iter().any(|old| old.id == track.id);
                    let new = extras.tracks.into_iter().filter(|t| !known(t)).collect::<Vec<_>>();
                    self.queue.extend(new);
                    (self.stations, self.station) = (extras.stations, 0);
                    self.prepare_next();
                }
                Err(_) => self.radio_for = None, // sıradaki şarkıda yeniden denenir
            },
            Msg::Extras(id, outcome) if self.is_current(&id) => {
                let extras = outcome.unwrap_or_default();
                let full = extras.tracks.iter().find(|track| track.id == id).cloned();
                self.each_copy(&id, |track| {
                    track.rating = extras.rating.or(track.rating);
                    if let Some(full) = &full {
                        complete(track, full);
                    }
                });
                self.extras = Some(extras);
                self.load_tab();
                #[cfg(target_os = "macos")]
                if self.player_page {
                    self.check_video_availability();
                    if self.video_mode {
                        self.load_video();
                    }
                }
            }
            Msg::Tuned(id, outcome) if self.is_current(&id) => match outcome {
                Ok(extras) => {
                    let played = self.current.map_or(0, |i| i + 1);
                    self.queue.truncate(played);
                    let known = |track: &Track| self.queue.iter().any(|old| old.id == track.id);
                    let new = extras.tracks.into_iter().filter(|t| !known(t)).collect::<Vec<_>>();
                    self.queue.extend(new);
                    self.prepare_next();
                }
                Err(e) => {
                    let error = self.explain(e);
                    self.say(&error);
                }
            },
            Msg::Lyrics(id, outcome) if self.is_current(&id) => {
                self.lyrics = match outcome {
                    Ok(Some(lyrics)) => Lazy::Ready(lyrics),
                    Ok(None) => Lazy::Missing(NO_LYRICS.into()),
                    Err(e) => Lazy::Missing(e.to_string()),
                };
            }
            Msg::Translation(id, outcome) if self.is_current(&id) => {
                let (translation, problem) = match outcome {
                    Ok(done) => (Lazy::Ready(done.lines), done.problem),
                    Err(e) => (Lazy::Missing(e.clone()), Some(e)),
                };
                self.translation = translation;
                if let Some(problem) = problem.filter(|_| self.settings.translate) {
                    self.say(&problem);
                }
            }
            Msg::Related(id, outcome) if self.is_current(&id) => {
                self.related = match outcome {
                    Ok(feed) => Lazy::Ready(feed),
                    Err(e) => Lazy::Missing(e.to_string()),
                };
            }
            Msg::Radio(..)
            | Msg::Extras(..)
            | Msg::Lyrics(..)
            | Msg::Related(..)
            | Msg::Translation(..)
            | Msg::Tuned(..) => {
                // eski şarkı
            }
            Msg::Enqueued(next, outcome) => match outcome {
                Ok(tracks) => {
                    let end = self.queue.len();
                    let at = self.current.filter(|_| next).map_or(end, |i| i + 1);
                    self.say(&format!("{} şarkı sıraya eklendi", tracks.len()));
                    self.queue.splice(at..at, tracks);
                    self.prepare_next();
                }
                Err(e) => {
                    let error = self.explain(e);
                    self.say(&error);
                }
            },
            Msg::Refused(undo, error) => self.undo(undo, error),
            Msg::Choices(number, outcome) => self.receive_choices(number, outcome),
            Msg::Credits(number, outcome) => self.receive_credits(number, outcome),
            Msg::FormSent(number, fields, outcome) => self.receive_form(number, fields, outcome),
            Msg::ListDeleted(list, outcome) => self.list_deleted(&list, outcome),
            Msg::ListChanged(id) => self.list_changed(&id),
            Msg::Noted(outcome) => {
                self.history_error = outcome.map_err(|e| self.explain(e)).err();
            }
            Msg::Media(button) => match (button, &self.phase) {
                (Button::Play, Phase::Playing) | (Button::Pause, Phase::Paused) => {}
                (Button::Play | Button::Pause, _) => self.toggle(),
                (Button::Next, _) => self.apply(Action::Next),
                (Button::Previous, _) => self.apply(Action::Previous),
            },
            Msg::Tray(press) => match press {
                Press::Open => {
                    self.wish = Some(Wish::Show);
                    // Windows'la birlikte açıldıysak internet o an gelmemiş olabilir.
                    if self.page().error.is_some() {
                        self.reload();
                    }
                    if self.library_error.is_some() {
                        self.load_account();
                    }
                }
                Press::Quit => self.wish = Some(Wish::Quit),
                Press::Toggle => self.toggle(),
                Press::Next => self.apply(Action::Next),
                Press::Previous => self.apply(Action::Previous),
            },
            Msg::Discord(status) => self.discord_status = status,
            Msg::SolverReady => {
                self.ask_premium();
                if self.account == Account::SignedIn && solver::ready().is_some() {
                    self.prepare_waiting();
                }
            }
            Msg::Mixes(mixes) => self.mixes = mixes,
            Msg::Speakers(speakers) => self.speakers = speakers,
            Msg::Stats(number, plays) => self.receive_stats(number, plays),
            Msg::SignInEnded(Ok(session)) => {
                self.client.login.set(Some(session));
                self.account = Account::SignedIn;
                self.route = Route::default();
                // Eldeki adresler 128 kbps; girişle yeniden bulunsunlar.
                self.addresses.clear();
                self.prepare_next();
                self.load_account();
                self.start_over();
                self.prepare_solver();
            }
            Msg::SignInEnded(Err(e)) => {
                self.account = Account::SignedOut;
                self.library_error = Some(e);
            }
            // Bu arada çıkış yapıldıysa hesabın bilgileri artık bizi ilgilendirmiyor.
            Msg::Library(_) | Msg::Profile(_) | Msg::Premium(_) if self.account != Account::SignedIn => {}
            Msg::Library(outcome) => {
                self.library_loading = false;
                match outcome {
                    Ok(playlists) => self.playlists = playlists,
                    Err(e) => self.library_error = Some(self.explain(e)),
                }
            }
            Msg::Premium(premium) => self.premium = premium.or(self.premium),
            Msg::Profile(outcome) => match outcome {
                Ok(profile) => self.profile = Some(profile),
                Err(e) => self.library_error = Some(self.explain(e)),
            },
            Msg::Cover(key, picture) => self.covers.insert(&self.outbox.ctx, key, picture),
            Msg::Resolved(id, from, outcome) => {
                self.watch_route(from, &outcome);
                self.route.heard(&outcome);
                self.receive_address(id, outcome);
            }
            Msg::Release { trouble, version, release } => self.receive_release(trouble, version, release),
            Msg::LookForVersion => self.look_for_version(false),
            Msg::Version(asked, found) => self.receive_version(asked, found),
            Msg::Renewed(outcome) => self.receive_renewal(outcome),
            Msg::Repaired(outcome) => self.receive_repair(outcome),
            Msg::Missing(missing) => self.receive_missing(missing),
            Msg::SetUp(outcome) => self.receive_set_up(outcome),
            Msg::Player(generation, _) if generation != self.loaded => {} // eski şarkı
            Msg::Player(_, Event::Started) => {
                self.phase = Phase::Playing;
                self.resume_at = None;
                self.prepare_next();
                self.load_extras();
            }
            Msg::Player(_, Event::Crossed(number)) => self.cross(number),
            Msg::Player(_, Event::Finished) if self.sleep == Some(Sleep::SongEnd) => {
                self.sleep_after_song();
            }
            Msg::Player(_, Event::Finished) => match (self.settings.repeat, self.current) {
                (Repeat::One, Some(current)) => self.play(current),
                _ => match self.next_index() {
                    Some(next) => self.play(next),
                    None => {
                        self.close_listening();
                        self.phase = Phase::Idle;
                    }
                },
            },
            Msg::Player(_, Event::Failed(e)) => self.try_next_source(e),
            #[cfg(target_os = "macos")]
            Msg::Video(id, outcome) if self.is_current(&id) && self.video_mode => {
                self.receive_video(outcome);
            }
            #[cfg(target_os = "macos")]
            Msg::VideoChecked(id, outcome) if self.is_current(&id) => {
                self.receive_video_check(outcome);
            }
            #[cfg(target_os = "macos")]
            Msg::Video(..) | Msg::VideoChecked(..) => {}
        }
    }

    /// Yanıtın ait olduğu sayfa hâlâ duruyorsa onu ve (hata değilse) içeriği döner.
    fn answer<T>(
        &mut self,
        number: u64,
        outcome: Result<T, ApiError>,
    ) -> Option<(&mut Page, Option<T>)> {
        let outcome = outcome.map_err(|e| self.explain(e));
        let page = self.pages.iter_mut().find(|page| page.number == number)?;
        page.loading = false;
        page.error = outcome.as_ref().err().cloned();
        Some((page, outcome.ok()))
    }

    /// Bir listenin sayfası geldi: açık sayfaya, sıraya ya da ikisine birden gider.
    fn receive_tracks(&mut self, number: u64, outcome: Result<PlaylistPage, ApiError>) {
        let outcome = outcome.map_err(|e| self.explain(e));
        let (mut start, mut failed) = (None, None);
        if let Some(source) = self.queue_from.as_mut().filter(|source| source.number == number) {
            start = source.start.take();
            match (&outcome, start) {
                (Ok(page), None) => self.queue.extend_from_slice(&page.tracks),
                (Err(e), Some(_)) => failed = Some(e.clone()),
                _ => {}
            }
        }
        if let Some(e) = failed {
            self.say(&e);
        }
        if let (Ok(page), Some(shuffled)) = (&outcome, start) {
            self.start_queue(page.tracks.clone(), 0, shuffled);
        }

        let Some(page) = self.pages.iter_mut().find(|page| page.number == number) else { return };
        let Body::List { list, details, tracks, .. } = &mut page.body else { return };
        let mut first = None;
        match outcome {
            Ok(found) => {
                if let Some((header, found)) = found.header {
                    let thumb = list.thumb.take().or(header.thumb);
                    *list = Playlist { id: list.id.clone(), thumb, ..header };
                    *details = found;
                }
                first = found.tracks.first().filter(|_| tracks.is_empty()).map(|t| t.id.clone());
                page.loading = found.next.is_some();
                tracks.extend(found.tracks);
            }
            Err(e) => {
                page.loading = false;
                page.error = Some(e);
            }
        }
        if let Some(first) = first.filter(|_| start.is_none()) {
            self.hint(first);
        }
    }

    fn receive_address(&mut self, id: String, outcome: Result<StreamInfo, String>) {
        if self.guessing.as_ref() == Some(&id) {
            self.guessing = None;
        }
        let wanted = self.phase == Phase::Loading && self.is_playing_stream(&id);
        match outcome {
            Ok(info) => {
                if !wanted {
                    self.player.prepare(&info);
                }
                self.addresses.insert(id, Address::Ready(info));
                if wanted {
                    self.load_current();
                }
            }
            Err(e) => {
                self.addresses.remove(&id);
                if wanted && self.needs_tools(&e) {
                    self.set_up(self.mending.missing.clone()); // bitince şarkıya dönülecek
                } else if wanted {
                    let signed_in = self.account == Account::SignedIn;
                    self.phase = Phase::Failed(match resolver::is_robot_check(&e) {
                        true if signed_in => "Şu an açılmıyor, biraz sonra dene".into(),
                        true => "YouTube şu an giriş istiyor".into(),
                        false => e,
                    });
                }
            }
        }
        if let Some(next) = self.next_guess.take() {
            self.guess(next);
        }
    }

    /// Çalan adres işe yaramadı; bir sonraki yoldan yeniden bul.
    fn try_next_source(&mut self, error: String) {
        let refused = self.player.refused();
        let Some(next) = self.route.next(self.source, refused, self.premium()) else {
            self.phase = Phase::Failed(error);
            return;
        };
        let first = self.route.start(Source::Direct, self.premium());
        if first > Source::Direct {
            // Bu hesaba açılmayan yollardan bulunmuş adresleri unut.
            self.addresses.retain(|_, address| {
                !matches!(address, Address::Ready(info) if info.source < first)
            });
        } else if self.source == Source::Direct && refused {
            // Sıradakiler de takılmasın: aynı yoldan bulunmuş adresleri unut.
            solver::replace(self.client.agent.clone());
            self.addresses.retain(|_, address| {
                !matches!(address, Address::Ready(info) if info.source == Source::Direct)
            });
        }
        let reached = self.player.position();
        self.resume_at = Some(reached).filter(|&s| s > 1.0).or(self.resume_at);
        self.continues = true;
        if let Some(id) = self.playback_id() {
            self.addresses.remove(&id);
            self.phase = Phase::Loading;
            self.find_address(id, next);
        }
    }

    // --- Sayfalar -------------------------------------------------------------------

    /// Girişsiz şarkıları da yt-dlp bulsun.
    #[cfg(test)]
    pub(crate) fn distrust_guest_route(&mut self) {
        self.route = Route::without_guest();
        self.addresses.clear();
    }

    fn new_number(&mut self) -> u64 {
        self.last_number += 1;
        self.last_number
    }

    fn push(&mut self, number: u64, body: Body) {
        /// Geri dönülebilecek sayfa sayısı; sonsuza kadar bellekte birikmesinler.
        const DEPTH: usize = 12;
        if self.pages.len() >= DEPTH {
            self.pages.remove(1);
        }
        self.pages.push(Page { number, loading: true, error: None, body });
    }

    fn open_feed(&mut self, link: Link) {
        // Kitaplığın bölümleri arasında gezmek geçmişte tek sayfa sayılsın.
        let old = self.pages.last().map(|page| &page.body);
        if is_library(&link) && matches!(old, Some(Body::Feed { link, .. }) if is_library(link)) {
            self.pages.pop();
        }
        let number = self.new_number();
        self.push(number, Body::Feed { link: link.clone(), feed: Feed::default(), chip: None });
        self.load_feed(number, link);
    }

    fn load_feed(&self, number: u64, link: Link) {
        let client = self.client.clone();
        self.outbox.run(move || Msg::Feed(number, client.feed(&link)));
    }

    fn open_list(&mut self, list: Playlist) {
        let number = self.new_number();
        let alive = self.load_list(number, list.id.clone());
        let details = Details::default();
        self.push(number, Body::List { list, details, tracks: Vec::new(), alive });
    }

    /// İlk 100 şarkı hemen gelir, gerisi arkadan.
    fn load_list(&self, number: u64, id: String) -> Alive {
        let alive = Alive::default();
        let watch = Arc::downgrade(&alive);
        let (client, outbox) = (self.client.clone(), self.outbox.clone());
        if mixes::is_mix(&id) {
            outbox.run(move || {
                Msg::Page(number, Ok(PlaylistPage { tracks: mix(&id), ..PlaylistPage::default() }))
            });
            return alive;
        }
        thread::spawn(move || {
            let mut page = client.playlist(&id);
            loop {
                let next = page.as_ref().ok().and_then(|p| p.next.clone());
                outbox.send(Msg::Page(number, page));
                match next {
                    Some(token) if watch.strong_count() > 0 => page = client.next_page(&token),
                    _ => return,
                }
            }
        });
        alive
    }

    fn go(&mut self, section: Section) {
        self.player_page = false;
        self.query.clear();
        let already_home = section == Section::Home && self.section() == Some(section);
        self.pages.truncate(1);
        if section == Section::Stats {
            self.open_stats();
        } else if section != Section::Home {
            self.open_feed(Link::new(section.id()));
        } else if already_home || self.page().error.is_some() {
            self.reload();
        }
    }

    fn back(&mut self) {
        #[cfg(target_os = "macos")]
        if self.dialog.is_none() && self.player_page && self.video_theater {
            self.video_theater = false;
            return;
        }
        if self.dialog.take().is_some() || std::mem::take(&mut self.player_page) {
            return;
        }
        if self.pages.len() > 1 {
            self.pages.pop();
        }
        self.query = match &self.page().body {
            Body::Search { query, .. } => query.clone(),
            _ => String::new(),
        };
    }

    /// Açık sayfayı baştan yükler. Yeni numara alır ki yoldaki eski yanıt karışmasın.
    fn reload(&mut self) {
        let number = self.new_number();
        let Some(page) = self.pages.last_mut() else { return };
        (page.number, page.loading, page.error) = (number, true, None);
        match &mut page.body {
            Body::Feed { link, feed, chip } => {
                feed.shelves.clear();
                feed.next = None;
                let link = chip.map_or(&*link, |chip| &feed.chips[chip].link).clone();
                self.load_feed(number, link);
            }
            Body::List { list, tracks, .. } => {
                tracks.clear();
                let fresh = {
                    let id = list.id.clone();
                    self.load_list(number, id)
                };
                if let Some(Body::List { alive, .. }) = self.pages.last_mut().map(|p| &mut p.body) {
                    *alive = fresh;
                }
            }
            Body::Search { query, kind, feed } => {
                *feed = Feed::default();
                let (client, query, kind) = (self.client.clone(), query.clone(), *kind);
                self.outbox.run(move || Msg::Found(number, client.search(&query, kind)));
            }
            Body::Stats(_) => self.load_stats(number),
        }
    }

    fn choose_chip(&mut self, index: usize) {
        if let Some(Body::Feed { chip, .. }) = self.pages.last_mut().map(|page| &mut page.body) {
            *chip = if *chip == Some(index) { None } else { Some(index) };
            self.reload();
        }
    }

    fn more(&mut self) {
        let client = self.client.clone();
        let Some(page) = self.pages.last_mut().filter(|page| !page.loading) else { return };
        let number = page.number;
        let (feed, searching) = match &mut page.body {
            Body::Feed { feed, .. } => (feed, false),
            Body::Search { feed, .. } => (feed, true),
            Body::List { .. } | Body::Stats(_) => return, // listenin devamı kendiliğinden geliyor
        };
        let Some(token) = feed.next.take() else { return };
        page.loading = true;
        self.outbox.run(move || match searching {
            true => Msg::MoreFound(number, client.more_results(&token)),
            false => Msg::MoreShelves(number, client.more_shelves(&token)),
        });
    }

    fn suggest(&mut self, text: String) {
        let text = text.trim().to_owned();
        self.suggestions.opening.take_if(|link| *link != text); // vazgeçip başka şey yazdı
        if self.suggestions.asked.is_some() {
            self.suggestions.waiting = Some(text);
            return;
        }
        self.suggestions.asked = Some(text.clone());
        let client = self.client.clone();
        self.outbox.run(move || {
            let found = match (links::is_link(&text), links::read(&text)) {
                (true, None) => Err(ApiError::Other("Bu bağlantı tanınmadı. YouTube bağlantısı olmalı".into())),
                (_, Some(place)) => {
                    let cards = client.look_up(&place);
                    cards.map(|cards| cards.into_iter().map(|card| Suggestion::Card(Box::new(card))).collect())
                }
                _ => client.suggest(&text),
            };
            Msg::Suggested(text, found)
        });
    }

    /// Bağlantıda Enter'a basıldı: şarkıysa çalar, liste ya da sanatçıysa sayfası açılır.
    fn open_link(&mut self, link: String) {
        if self.suggestions.list_for == link && !self.suggestions.list.is_empty() {
            return self.open_first_suggestion();
        }
        self.suggestions.opening = Some(link.clone());
        if self.suggestions.asked.as_ref() != Some(&link) {
            self.suggest(link);
        }
    }

    fn open_first_suggestion(&mut self) {
        if let Some(first) = self.suggestions.list.first().map(Action::from) {
            self.apply(first);
        }
    }

    /// Yapıştırılan bağlantı bir şarkıysa kimliği; tıklanmadan hazırlansın.
    fn pasted_song(&self) -> Option<String> {
        let link = links::is_link(&self.suggestions.list_for);
        match self.suggestions.list.first().filter(|_| link)? {
            Suggestion::Card(card) => match &card.target {
                Target::Song(track) => Some(track.id.clone()),
                _ => None,
            },
            Suggestion::Query { .. } => None,
        }
    }

    fn search(&mut self) {
        let query = self.query.trim().to_owned();
        if query.is_empty() {
            return;
        }
        if links::is_link(&query) {
            return self.open_link(query);
        }
        self.player_page = false;
        // Art arda aramalar geçmişte tek sayfa sayılsın.
        let mut kind = Kind::All;
        if let Body::Search { kind: old, .. } = self.page().body {
            kind = old;
            self.pages.pop();
        }
        let number = self.new_number();
        self.push(number, Body::Search { query, kind, feed: Feed::default() });
        self.reload();
    }

    fn search_kind(&mut self, wanted: Kind) {
        if let Some(Body::Search { kind, .. }) = self.pages.last_mut().map(|page| &mut page.body) {
            *kind = wanted;
            self.reload();
        }
    }

    // --- Hesap ----------------------------------------------------------------------

    fn sign_in(&mut self, ask: fn() -> Result<Session, String>) {
        if self.account != Account::SignedOut {
            return;
        }
        self.account = Account::SigningIn;
        self.library_error = None;
        self.outbox.run(move || Msg::SignInEnded(ask()));
    }

    fn sign_out(&mut self) {
        let failed = login::forget().err();
        self.forget_account();
        self.library_error = failed.map(|e| format!("Oturum silinemedi: {e}"));
        self.addresses.clear();
        self.dialog = None;
        self.start_over();
    }

    fn forget_account(&mut self) {
        self.client.login.set(None);
        self.account = Account::SignedOut;
        self.route = Route::default();
        self.profile = None;
        self.premium = None;
        self.playlists.clear();
        self.library_loading = false;
    }

    /// Giriş ya da çıkışla bütün sayfalar değişir.
    fn start_over(&mut self) {
        self.pages.truncate(1);
        if let Some(Body::Feed { feed, chip, .. }) = self.pages.last_mut().map(|p| &mut p.body) {
            (*feed, *chip) = (Feed::default(), None);
        }
        self.reload();
    }

    /// Hatayı yazıya çevirir. Oturum ölmüşse giriş düğmesi yeniden görünsün.
    fn explain(&mut self, error: ApiError) -> String {
        if matches!(error, ApiError::SignedOut) {
            self.forget_account();
        }
        error.to_string()
    }

    fn load_account(&mut self) {
        if self.account != Account::SignedIn {
            return;
        }
        self.library_loading = true;
        self.library_error = None;
        let client = self.client.clone();
        self.outbox.run(move || Msg::Library(client.playlists()));
        let client = self.client.clone();
        self.outbox.run(move || Msg::Profile(client.profile()));
        self.ask_premium();
    }

    fn ask_premium(&self) {
        if self.account == Account::SignedIn && solver::ready().is_some() {
            let client = self.client.clone();
            self.outbox.run(move || Msg::Premium(resolver::has_premium(&client)));
        }
    }

    /// 256 kbps dinlenebiliyor mu? `None`: henüz bilinmiyor.
    pub(crate) fn premium(&self) -> Option<bool> {
        if self.account == Account::SignedOut { Some(false) } else { self.premium }
    }

    fn change_settings(&mut self, settings: Settings) {
        let old = std::mem::replace(&mut self.settings, settings);
        if old.high_quality != self.settings.high_quality {
            self.client.high_quality = self.settings.high_quality;
            self.addresses.clear(); // eldekiler eski kalitede
        }
        if old.alarm != self.settings.alarm {
            self.arm();
        }
        let loading = matches!(self.translation, Lazy::Loading);
        if old.translate_email != self.settings.translate_email && !loading {
            self.translation = Lazy::NotAsked; // hak dolduğu için yarım kaldıysa tamamlansın
        }
        self.follow_tray();
        let new = &self.settings;
        self.player.set_equalizer(&bands(new));
        self.player.set_shape(new.tempo(), new.level);
        self.player.set_speaker(new.speaker.as_ref().map(|speaker| speaker.id.clone()));
        if old.crossfade != new.crossfade {
            self.lined_up = None; // yeni uzunlukla baştan verilsin
            self.player.call_off();
        }
        if old.discord != new.discord {
            self.connect_discord();
        }
        self.settings.save();
        self.saved = self.settings.clone();
        self.prepare_next();
        self.outbox.ctx.request_repaint(); // tema bir sonraki karede yerine oturuyor
    }

    /// Seçilen ses çıkışı çekildiyse bir kez haber verir. Her karede çağrılır.
    fn notice_speaker(&mut self) {
        let astray = self.player.astray();
        if std::mem::replace(&mut self.astray, astray) != astray
            && let (true, Some(speaker)) = (astray, &self.settings.speaker)
        {
            let text = format!("{} bağlı değil; ses Windows'un seçtiği aygıttan çıkıyor", speaker.name);
            self.say(&text);
        }
    }

    fn connect_discord(&mut self) {
        self.discord = None; // eskisi bağlantıyı kapatsın
        self.discord_status = discord::Status::Searching;
        if self.settings.discord {
            let outbox = self.outbox.clone();
            let report = move |status| outbox.send(Msg::Discord(status));
            self.discord = Some(Discord::start(report));
        }
    }

    fn say(&mut self, text: &str) {
        self.toast = Some((text.to_owned(), Instant::now()));
        self.outbox.ctx.request_repaint_after(ui::TOAST + Duration::from_millis(50));
    }

    // --- Çalma ----------------------------------------------------------------------

    /// Sırayı bu şarkıyla değiştirir; açıksa benzerleri arkasına eklenir.
    fn play_alone(&mut self, track: Track) {
        if self.is_current(&track.id) && matches!(self.phase, Phase::Playing | Phase::Paused) {
            return self.toggle();
        }
        self.queue_from = None;
        self.start_queue(vec![track], 0, false);
    }

    fn play_page(&mut self, index: usize, shuffled: bool) {
        let Some(page) = self.pages.last() else { return };
        let Body::List { tracks, alive, .. } = &page.body else { return };
        let same = tracks.get(index).is_some_and(|track| self.is_current(&track.id));
        let from_here = self.queue_from.as_ref().is_some_and(|from| from.number == page.number);
        if same && from_here && !shuffled && matches!(self.phase, Phase::Playing | Phase::Paused) {
            return self.toggle();
        }
        let tracks = tracks.clone();
        self.queue_from =
            Some(QueueSource { number: page.number, _alive: Some(alive.clone()), start: None });
        self.start_queue(tracks, index, shuffled);
    }

    fn start_queue(&mut self, mut tracks: Vec<Track>, index: usize, shuffled: bool) {
        if index >= tracks.len() {
            return self.say("Bu listede çalınabilecek şarkı yok");
        }
        if shuffled {
            shuffle(&mut tracks);
        }
        self.queue = tracks;
        self.radio_for = None;
        self.stations.clear();
        self.play(index);
        self.extend_queue(false);
    }

    /// Sıranın sonuna gelindiyse çalan şarkının benzerlerini ekler.
    fn extend_queue(&mut self, always: bool) {
        let loading = self.queue_from.as_ref().is_some_and(|from| {
            self.pages.iter().any(|page| page.number == from.number && page.loading)
        });
        let last = self.current.is_some_and(|i| i + 1 == self.queue.len());
        let wanted = always || self.settings.autoplay && self.settings.repeat == Repeat::Off;
        let Some(id) = self.current_track().map(|track| track.id.clone()) else { return };
        if !last || !wanted || loading || self.radio_for.as_ref() == Some(&id) {
            return;
        }
        self.radio_for = Some(id.clone());
        let client = self.client.clone();
        self.outbox.run(move || {
            let extras = client.extras(Some(&id), Some(&format!("RDAMVM{id}")));
            Msg::Radio(id, extras)
        });
    }

    /// Radyonun havasını değiştirir: çalan şarkı kalır, sonrası yenilenir.
    fn tune(&mut self, index: usize) {
        let (Some(station), Some(track)) = (self.stations.get(index).cloned(), self.current_track())
        else {
            return;
        };
        let id = track.id.clone();
        self.station = index;
        let client = self.client.clone();
        self.outbox.run(move || {
            let found = client.station(&station);
            Msg::Tuned(id, found)
        });
    }

    fn move_in_queue(&mut self, from: usize, to: usize) {
        if from >= self.queue.len() || to > self.queue.len() {
            return; // sürüklerken sıra değişmiş
        }
        move_item(&mut self.queue, from, to);
        let landed = if from < to { to - 1 } else { to };
        self.current = self.current.map(|current| match current {
            _ if current == from => landed,
            _ if from < current && current <= landed => current - 1,
            _ if landed <= current && current < from => current + 1,
            _ => current,
        });
        self.look.keep_scroll(self.current);
        self.prepare_next();
    }

    fn is_current(&self, id: &str) -> bool {
        self.current_track().is_some_and(|track| track.id == id)
    }

    fn playback_id(&self) -> Option<String> {
        #[cfg(target_os = "macos")]
        if let Some(clip) = &self.video_clip_id {
            return Some(clip.clone());
        }
        self.current_track().map(|t| t.id.clone())
    }

    fn is_playing_stream(&self, id: &str) -> bool {
        self.playback_id().as_deref() == Some(id)
    }

    pub(crate) fn active_seconds(&self) -> Option<u32> {
        #[cfg(target_os = "macos")]
        if let Some(secs) = self.video_clip_seconds {
            return Some(secs);
        }
        self.current_track().and_then(|t| t.seconds)
    }

    #[cfg(target_os = "macos")]
    fn reset_video(&mut self) {
        self.video_player.stop();
        self.video_state = Lazy::NotAsked;
        self.video_availability = crate::video::Availability::Unknown;
        self.video_prefetched = None;
        self.video_clip_id = None;
        self.video_clip_seconds = None;
        self.video_rect = None;
    }

    #[cfg(target_os = "macos")]
    fn check_video_availability(&mut self) {
        use crate::video::Availability;
        if self.video_availability != Availability::Unknown {
            return;
        }
        let Some(track) = self.current_track().cloned() else { return };
        if track.video_id.is_some() || track.is_video {
            self.video_availability = Availability::Available;
            return;
        }
        // `extras` henüz gelmediyse önce onun `counterpart` / `is_video` bilgisini bekle.
        if self.extras.is_none() && self.phase != Phase::Idle {
            return;
        }
        self.video_availability = Availability::Checking;
        let id = track.id.clone();
        let client = self.client.clone();
        self.outbox.run(move || Msg::VideoChecked(id, crate::video::resolve(&client, &track)));
    }

    #[cfg(target_os = "macos")]
    fn receive_video_check(&mut self, outcome: Result<crate::video::ResolvedVideo, String>) {
        use crate::video::Availability;
        match outcome {
            Ok(resolved) => {
                self.video_availability = Availability::Available;
                if self.video_mode && matches!(self.video_state, Lazy::NotAsked | Lazy::Loading) {
                    self.receive_video(Ok(resolved));
                } else {
                    self.video_prefetched = Some(resolved);
                }
            }
            Err(_) => {
                self.video_availability = Availability::Unavailable;
                self.video_prefetched = None;
                if self.video_mode {
                    self.video_mode = false;
                    self.video_theater = false;
                    self.video_player.stop();
                    self.video_state = Lazy::NotAsked;
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn load_video(&mut self) {
        if !self.video_mode || !self.player_page || !matches!(self.video_state, Lazy::NotAsked) {
            return;
        }
        if self.video_availability == crate::video::Availability::Unavailable {
            self.video_mode = false;
            self.video_theater = false;
            return;
        }
        if let Some(prefetched) = self.video_prefetched.take() {
            self.receive_video(Ok(prefetched));
            return;
        }
        if self.video_availability == crate::video::Availability::Checking {
            self.video_state = Lazy::Loading;
            return;
        }
        let Some(track) = self.current_track().cloned() else { return };
        let id = track.id.clone();
        let client = self.client.clone();
        self.video_state = Lazy::Loading;
        self.outbox.run(move || Msg::Video(id, crate::video::resolve(&client, &track)));
    }

    #[cfg(target_os = "macos")]
    fn set_video_mode(&mut self, on: bool) {
        if self.video_mode == on {
            return;
        }
        if on && self.video_availability != crate::video::Availability::Available {
            return;
        }
        self.video_mode = on;
        if !on {
            self.video_theater = false;
            self.video_player.stop();
            self.video_state = Lazy::NotAsked;
            self.video_clip_seconds = None;
            if self.video_clip_id.take().is_some() {
                let pos = self.position();
                let start = match self.current_track().and_then(|t| t.seconds) {
                    Some(s) if pos >= f64::from(s) - 2.0 => 0.0,
                    _ => pos,
                };
                self.resume_at = Some(start);
                self.continues = true;
                self.phase = Phase::Loading;
                self.load_current();
            }
        } else {
            self.video_state = Lazy::NotAsked;
            self.load_video();
        }
    }

    #[cfg(target_os = "macos")]
    fn receive_video(&mut self, outcome: Result<crate::video::ResolvedVideo, String>) {
        match outcome {
            Ok(resolved) => {
                self.video_availability = crate::video::Availability::Available;
                let pos = self.position();
                let start = match resolved.seconds {
                    Some(s) if pos >= f64::from(s) - 2.0 => 0.0,
                    _ => pos,
                };
                self.video_player.load(&resolved.url, &resolved.user_agent, start);
                if resolved.switched {
                    self.video_clip_id = Some(resolved.video_id.clone());
                    self.video_clip_seconds = resolved.seconds;
                    if matches!(self.phase, Phase::Playing | Phase::Paused | Phase::Loading) {
                        self.resume_at = Some(start);
                        self.continues = true;
                        self.phase = Phase::Loading;
                        self.load_current();
                    }
                }
                self.video_state = Lazy::Ready(resolved);
            }
            Err(e) if e == crate::video::NO_VIDEO => {
                self.video_availability = crate::video::Availability::Unavailable;
                self.video_mode = false;
                self.video_theater = false;
                self.video_player.stop();
                self.video_state = Lazy::NotAsked;
            }
            Err(e) => self.video_state = Lazy::Missing(e),
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn sync_video(&self, can_show: bool, cutout: Option<egui::Rect>) {
        let ready = matches!(self.video_state, Lazy::Ready(_));
        let playing = self.phase == Phase::Playing;
        let audio_secs = match self.scrub {
            Some(at) => f64::from(at) * self.active_seconds().map_or(0.0, f64::from),
            None => self.position(),
        };
        self.video_player.sync(
            can_show && ready,
            self.video_rect,
            cutout,
            playing && self.scrub.is_none(),
            audio_secs,
            self.settings.speed,
        );
    }

    fn play(&mut self, index: usize) {
        self.close_listening();
        self.open(index, None);
    }

    /// `from` verilirse yarıda kalmış şarkı o saniyesinden sürer.
    fn open(&mut self, index: usize, from: Option<f64>) {
        self.player.stop();
        self.lined_up = None;
        self.point_at(index);
        #[cfg(target_os = "macos")]
        if self.video_mode && matches!(self.video_state, Lazy::Ready(_)) {
            self.video_player.seek(from.unwrap_or(0.0));
        }
        (self.resume_at, self.continues) = (from, from.is_some());
        self.phase = Phase::Loading;
        (self.kbps, self.has_high) = (None, None);
        self.load_current();
    }

    /// Çalan şarkı olarak bunu gösterir.
    fn point_at(&mut self, index: usize) {
        let id = self.queue.get(index).map(|track| track.id.clone());
        if self.extras_for != id {
            self.extras_for = id;
            self.extras = None;
            self.lyrics = Lazy::NotAsked;
            self.translation = Lazy::NotAsked;
            self.related = Lazy::NotAsked;
            #[cfg(target_os = "macos")]
            self.reset_video();
        }
        self.current = Some(index);
        self.scrub = None;
        (self.resume_at, self.continues) = (None, false);
        #[cfg(target_os = "macos")]
        if self.player_page {
            self.check_video_availability();
        }
    }

    /// Bu adresten çalıyoruz.
    fn play_from(&mut self, info: &StreamInfo) {
        (self.kbps, self.has_high) = (info.kbps, info.has_high);
        if info.has_high == Some(true) {
            self.premium = Some(true);
        }
        self.source = info.source;
        #[cfg(target_os = "macos")]
        if self.video_clip_id.is_some() {
            self.video_clip_seconds = self.video_clip_seconds.or(info.seconds);
            return;
        }
        // Ana sayfadaki şarkıların süresi yazmıyor; adresten öğreniyoruz.
        if let Some(track) = self.current.and_then(|i| self.queue.get_mut(i)) {
            track.seconds = track.seconds.or(info.seconds);
        }
    }

    /// Yumuşak geçiş açıksa ve şarkının sonu yaklaştıysa sıradakini motora verir; sıra
    /// değiştiyse yenisini. Her karede çağrılır.
    fn line_up(&mut self) {
        /// Geçişten bu kadar önce verilir ki şarkının başı rahatça insin.
        const EARLY: f64 = 20.0;
        let fade = f64::from(self.settings.crossfade);
        let stops = self.settings.repeat == Repeat::One || self.sleep == Some(Sleep::SongEnd);
        let wanted = fade > 0.0 && !stops;
        let next = self.next_index().filter(|next| wanted && Some(*next) != self.current);
        let next = next.map(|i| self.queue[i].id.clone());
        if self.lined_up.as_ref().map(|(id, _)| id) == next.as_ref() {
            return;
        }
        if self.lined_up.take().is_some() {
            self.player.call_off();
        }
        let seconds = self.active_seconds();
        let (Some(next), Some(seconds), Phase::Playing) = (next, seconds, &self.phase) else { return };
        // Ayarlar duyulan saniyeyi söylüyor; hızlı çalan şarkı o sürede daha çok yol alır.
        let speed = f64::from(self.settings.speed);
        let early = (f64::from(seconds) - self.player.position()) / speed - fade - EARLY;
        if early > 0.0 {
            // Pencere görünmüyorken başka uyandıran yok.
            let wait = Duration::from_secs_f64(early + 0.05);
            return self.outbox.ctx.request_repaint_after(wait);
        }
        // Adresi yoksa ya da bozuksa geçiş olmaz; şarkı bitince olağan yoldan açılır.
        let Some(Address::Ready(info)) = self.addresses.get(&next) else { return };
        if !info.is_fresh() {
            self.find_address(next, Source::Direct);
        } else if let Ok(number) = self.player.line_up(info.clone(), fade) {
            self.lined_up = Some((next, number));
        }
    }

    /// Motor yumuşak geçişi yaptı, `number` yüklemesi duyuluyor.
    fn cross(&mut self, number: u64) {
        let Some(next) = self.next_index() else {
            self.player.stop();
            self.phase = Phase::Idle;
            return;
        };
        let id = self.queue[next].id.clone();
        if self.lined_up.take() != Some((id.clone(), number)) {
            return self.play(next); // geçiş hazırlanırken sıra değişti
        }
        self.player.crossed();
        self.loaded = number;
        self.point_at(next);
        self.start_listening();
        if let Some(Address::Ready(info)) = self.addresses.get(&id) {
            self.play_from(&info.clone());
        }
        self.prepare_next();
        self.load_extras();
        if self.sleep == Some(Sleep::SongEnd) {
            // Geçiş, zamanlayıcı kurulmadan önce başlamıştı.
            self.toggle();
            self.sleep = None;
        }
    }

    /// Adres hazırsa çalmaya başlar, değilse buldurur; bulununca tekrar buraya gelinir.
    fn load_current(&mut self) {
        let Some(id) = self.playback_id() else { return };
        match self.addresses.get(&id) {
            Some(Address::Ready(info)) if info.is_fresh() => {
                let info = info.clone();
                self.play_from(&info);
                match self.player.load(info, self.resume_at.unwrap_or(0.0)) {
                    Ok(generation) => {
                        let continues = std::mem::take(&mut self.continues);
                        // Yarıda kalıp süren şarkı geçmişe ikinci kez işlenmesin.
                        if continues && self.noted == self.loaded {
                            self.noted = generation;
                        }
                        if !continues || self.listening.is_none() {
                            self.start_listening();
                        }
                        self.loaded = generation;
                    }
                    Err(e) => self.phase = Phase::Failed(e),
                }
            }
            _ => self.find_address(id, Source::Direct),
        }
    }

    fn load_extras(&mut self) {
        if self.extras.is_some() {
            return;
        }
        let Some(id) = self.current_track().map(|track| track.id.clone()) else { return };
        let client = self.client.clone();
        self.outbox.run(move || {
            let extras = client.extras(Some(&id), None);
            Msg::Extras(id, extras)
        });
    }

    /// Oynatıcı sayfasında açık olan sekmenin içeriğini, gerekiyorsa ister.
    fn load_tab(&mut self) {
        let (Some(track), Some(extras)) = (self.current_track(), &self.extras) else { return };
        let (id, client) = (track.id.clone(), self.client.clone());
        match (self.tab, &self.lyrics, &self.related) {
            _ if !self.player_page => {}
            (Tab::Lyrics, Lazy::NotAsked, _) => {
                let page = extras.lyrics.clone();
                let track = track.clone();
                self.lyrics = Lazy::Loading;
                self.outbox.run(move || {
                    // Önce YouTube Music sorgulanır; zamanlı söz varsa hemen kullanılır.
                    let yt = match page {
                        Some(page) => client.lyrics(&page),
                        None => Ok(None),
                    };
                    if let Ok(Some(ref lyrics)) = yt
                        && lyrics.timed
                    {
                        return Msg::Lyrics(id, yt);
                    }
                    // YouTube zamanlı söz vermediyse LRCLIB'den gerçek zamanlı söz dene.
                    if let Some(synced) = crate::lyrics::from_lrclib(&client.agent, &track) {
                        return Msg::Lyrics(id, Ok(Some(synced)));
                    }
                    Msg::Lyrics(id, yt)
                });
            }
            (Tab::Related, _, Lazy::NotAsked) => match extras.related.clone() {
                Some(page) => {
                    self.related = Lazy::Loading;
                    self.outbox.run(move || Msg::Related(id, client.feed(&Link::new(&page))));
                }
                None => self.related = Lazy::Missing("Benzer içerik bulunamadı.".into()),
            },
            _ => {}
        }
    }

    /// Açıksa ekrandaki yabancı sözlerin çevirisini ister. Her karede çağrılır. Ayarlar açıkken
    /// bekler: e-posta yazılırken "…@example.co" da geçerli görünüyor, yarım adres gitmesin.
    fn translate(&mut self) {
        let shown = self.player_page && self.tab == Tab::Lyrics && self.dialog.is_none();
        let wanted = self.settings.translate && shown;
        let (Some(track), Lazy::Ready(lyrics), Lazy::NotAsked) =
            (self.current_track(), &self.lyrics, &self.translation)
        else {
            return;
        };
        if !wanted || lyrics.is_turkish() {
            return;
        }
        let (id, agent) = (track.id.clone(), self.client.agent.clone());
        let lines = lyrics.lines.iter().map(|line| line.text.clone()).collect::<Vec<_>>();
        let email = Some(self.settings.translate_email.clone()).filter(|email| translate::is_email(email));
        self.translation = Lazy::Loading;
        self.outbox.run(move || {
            let folder = session::data_dir();
            Msg::Translation(id, translate::translate(&agent, &folder, email.as_deref(), &lines))
        });
    }

    fn toggle_translation(&mut self) {
        if self.settings.translate && matches!(self.translation, Lazy::Missing(_)) {
            self.translation = Lazy::NotAsked; // yeniden dene
            return;
        }
        let translate = !self.settings.translate;
        self.change_settings(Settings { translate, ..self.settings.clone() });
    }

    /// Adres biliniyorsa şarkının başını da hazırlar.
    fn already_found(&mut self, id: &str) -> bool {
        match self.addresses.get(id) {
            Some(Address::Ready(info)) if info.is_fresh() => {
                self.player.prepare(info);
                true
            }
            Some(Address::Pending) => true,
            _ => false,
        }
    }

    fn hint(&mut self, id: String) {
        // Aynı şarkı için bir kez; adresi bulunamayanı fare üstündeyken deneyip durmayalım.
        if self.last_hint.as_ref() != Some(&id) {
            self.last_hint = Some(id.clone());
            self.guess(id);
        }
    }

    fn guess(&mut self, id: String) {
        if !self.route.may_guess() || self.is_current(&id) || self.already_found(&id) {
            return;
        }
        if self.guessing.is_some() {
            self.next_guess = Some(id);
        } else {
            self.guessing = Some(id.clone());
            self.find_address(id, Source::Direct);
        }
    }

    fn find_address(&mut self, id: String, from: Source) {
        if self.already_found(&id) {
            return;
        }
        self.addresses.insert(id.clone(), Address::Pending);
        let from = self.route.start(from, self.premium());
        let client = self.client.clone();
        self.outbox.run(move || {
            let outcome = resolver::resolve(&id, &client, from);
            Msg::Resolved(id, from, outcome)
        });
    }

    /// Geçen seferden kalan şarkı, düğmeye basılınca beklemeden başlasın.
    fn prepare_waiting(&mut self) {
        let waiting = self.current_track().filter(|_| self.phase == Phase::Idle);
        if let Some(id) = waiting.map(|track| track.id.clone()) {
            self.find_address(id, Source::Direct);
        }
    }

    /// Sıradaki şarkının adresini önden buldurur ki geçiş beklemesiz olsun.
    fn prepare_next(&mut self) {
        self.extend_queue(false);
        if !matches!(self.phase, Phase::Playing | Phase::Paused) {
            return;
        }
        if let Some(next) = self.next_index()
            && Some(next) != self.current
            && self.route.may_guess()
        {
            self.find_address(self.queue[next].id.clone(), Source::Direct);
        }
    }

    /// Discord'a çalan şarkıyı bildirir; aynı şeyi iki kez göndermemek `Discord`un işi.
    fn share(&mut self) {
        let playing = match self.phase {
            Phase::Loading => return, // iki şarkı arasında profil boşalıp dolmasın
            Phase::Playing => self.current_track().map(|track| (track, self.player.position())),
            _ => None,
        };
        let speed = f64::from(self.settings.speed);
        let activity = playing.map(|(track, at)| discord::Activity::new(track, at, speed));
        if let Some(discord) = &mut self.discord {
            discord.show(activity);
        }
    }

    /// Şarkı ya da çalma durumu değiştiyse Windows'a bildirir.
    fn announce(&mut self) {
        if self.media.is_none() {
            return;
        }
        let playing = matches!(self.phase, Phase::Playing | Phase::Loading);
        let now = self.current_track().map(|track| (track.id.clone(), playing));
        if now == self.announced {
            return;
        }
        let same = |(old, new): (&(String, bool), &(String, bool))| old.0 == new.0;
        let same = self.announced.as_ref().zip(now.as_ref()).is_some_and(same);
        let track = self.current_track();
        if let Some(media) = &self.media {
            if let Some(track) = track.filter(|_| !same) {
                let _ = media.show(track);
            }
            let _ = media.set_playing(now.as_ref().map(|(_, playing)| *playing));
        }
        self.announced = now;
    }

    fn next_index(&self) -> Option<usize> {
        let next = self.current.map_or(0, |i| i + 1);
        if next < self.queue.len() {
            return Some(next);
        }
        (self.settings.repeat == Repeat::All && !self.queue.is_empty()).then_some(0)
    }

    fn toggle(&mut self) {
        match self.phase {
            Phase::Playing => {
                self.player.set_paused(true);
                self.phase = Phase::Paused;
            }
            Phase::Paused => {
                self.player.set_paused(false);
                self.phase = Phase::Playing;
            }
            Phase::Idle | Phase::Failed(_) if !self.queue.is_empty() => {
                let index = self.current.unwrap_or(0);
                match self.resume_at {
                    Some(from) => self.open(index, Some(from)),
                    None => self.play(index),
                }
            }
            _ => {}
        }
    }

    fn remove(&mut self, index: usize) {
        self.queue.remove(index);
        match self.current {
            Some(current) if index < current => self.current = Some(current - 1),
            Some(current) if index == current => {
                if index < self.queue.len() {
                    self.play(index);
                } else {
                    self.close_listening();
                    self.player.stop();
                    self.lined_up = None;
                    self.current = None;
                    self.player_page = false;
                    #[cfg(target_os = "macos")]
                    self.reset_video();
                    self.phase = Phase::Idle;
                }
            }
            _ => self.prepare_next(),
        }
    }
}

/// İstatistiklerden hazırlanan karışığın şu anki şarkıları. Dosya okur; arka planda çağır.
fn mix(id: &str) -> Vec<Track> {
    mixes::tracks(&stats::load(), id, stats::now())
}

/// Ekolayzır kapalıysa bantlar düz.
fn bands(settings: &Settings) -> Gains {
    if settings.equalizer { settings.bands } else { equalizer::FLAT }
}

/// Kitaplığın "Şarkılar" bölümü.
pub const LIBRARY_SONGS: &str = "FEmusic_liked_videos";

/// Kitaplığın bölümleri.
pub const LIBRARY: [(&str, &str); 6] = [
    ("Oynatma listeleri", "FEmusic_liked_playlists"),
    ("Şarkılar", LIBRARY_SONGS),
    ("Albümler", "FEmusic_liked_albums"),
    ("Sanatçılar", "FEmusic_library_corpus_track_artists"),
    ("Abonelikler", "FEmusic_library_corpus_artists"),
    ("Podcast'ler", "FEmusic_library_non_music_audio_list"),
];

fn is_library(link: &Link) -> bool {
    LIBRARY.iter().any(|(_, id)| *id == link.id)
}

const NO_LYRICS: &str = "Bu şarkının sözleri yok.";

/// Aramada en üstte duran şarkı; büyük ihtimalle ona tıklanacak.
fn first_song(feed: &Feed) -> Option<String> {
    if let Some(top) = &feed.top {
        return match &top.card.target {
            Target::Song(track) => Some(track.id.clone()),
            _ => top.tracks.first().map(|track| track.id.clone()),
        };
    }
    feed.shelves.iter().find_map(|shelf| match &shelf.items {
        Items::Tracks(tracks) => tracks.first().map(|track| track.id.clone()),
        _ => None,
    })
}

/// Ana sayfadaki kutularda albüm, süre gibi şeyler yazmıyor; öğrenince tamamlıyoruz.
fn complete(track: &mut Track, full: &Track) {
    fn fill<T: Clone>(empty: &mut Option<T>, value: &Option<T>) {
        if empty.is_none() {
            empty.clone_from(value);
        }
    }
    if track.artist.is_empty() {
        track.artist.clone_from(&full.artist);
    }
    if track.album.is_none() && full.album_id.is_some() {
        track.album.clone_from(&full.album);
    }
    fill(&mut track.artist_id, &full.artist_id);
    fill(&mut track.album_id, &full.album_id);
    fill(&mut track.seconds, &full.seconds);
    fill(&mut track.saved, &full.saved);
    fill(&mut track.video_id, &full.video_id);
    track.is_video |= full.is_video;
}

/// Fisher-Yates karıştırması.
fn shuffle(tracks: &mut [Track]) {
    for i in (1..tracks.len()).rev() {
        // `RandomState` her seferinde farklı başlar; ayrı bir rastgele sayı paketi gerekmiyor.
        let random = RandomState::new().build_hasher().finish() as usize;
        tracks.swap(i, random % (i + 1));
    }
}

impl Screen for App {
    /// Pencere simge durumundayken de çağrılır; şarkı geçişleri bu yüzden burada.
    fn logic(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.inbox.try_recv() {
            self.receive(msg);
        }
        self.note_listening();
        self.count_listening();
        self.fall_asleep();
        self.wake_up();
        self.translate();
        self.line_up();
        self.notice_speaker();
        self.announce();
        if let Some(tray) = &self.tray {
            // Pencere saklıyken arayüz çizilmiyor, renkleri burada seçmezsek menüye eskisi gider.
            theme::choose(ctx, &self.settings);
            tray.follow(self.current_track(), &self.phase, self.has_next(), self.settings.glow);
        }
        self.share();
        #[cfg(target_os = "macos")]
        if !self.player_page || !self.video_mode {
            self.video_player.sync(false, None, None, false, 0.0, self.settings.speed);
        }
        self.remember(false);
    }

    fn placement(&self) -> Option<memory::Window> {
        self.window
    }

    fn window_moved(&mut self, window: memory::Window) {
        self.window = Some(window);
        self.changed = true;
    }

    fn window_created(&mut self, window: crate::shell::NativeWindow) {
        let outbox = self.outbox.clone();
        // Olmazsa yalnızca klavyenin medya tuşları çalışmaz.
        self.media = MediaKeys::new(window, move |button| outbox.send(Msg::Media(button))).ok();
        let outbox = self.outbox.clone();
        let on_press = move |press| outbox.send(Msg::Tray(press));
        self.tray = Tray::start(self.wants_tray(), self.client.agent.clone(), on_press).ok();
        self.connect_discord();
    }

    fn stays_in_tray(&self) -> bool {
        self.wants_tray() && self.tray.is_some()
    }

    fn wish(&mut self) -> Option<Wish> {
        self.wish.take()
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        for action in self.draw(ui) {
            self.apply(action);
        }
        self.covers.end_frame();
    }

    fn background(&self) -> Color32 {
        theme::colors().background
    }

    fn wants_gpu(&self) -> bool {
        self.settings.gpu
    }

    fn graphics_changed(&mut self, now: Graphics) {
        self.graphics = now;
    }
}

impl Drop for App {
    /// Son birkaç saniyede değişenler de yazılsın.
    fn drop(&mut self) {
        self.count_listening();
        self.remember(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shuffling_keeps_every_song() {
        let song = |i: u32| Track { id: i.to_string(), ..Track::default() };
        let mut tracks = (0..50).map(song).collect::<Vec<_>>();
        let before = tracks.clone();
        shuffle(&mut tracks);
        assert_ne!(tracks, before);
        tracks.sort_by_key(|track| track.id.parse::<u32>().unwrap());
        assert_eq!(tracks, before);
    }

    #[test]
    fn missing_details_are_filled_in() {
        let mut track = Track { artist: "Daft Punk".into(), ..Track::default() };
        let full = Track {
            artist: "Başkası".into(),
            album: Some("RAM".into()),
            album_id: Some("MPREb_1".into()),
            seconds: Some(370),
            saved: Some(true),
            ..Track::default()
        };
        complete(&mut track, &full);
        assert_eq!(track, Track { artist: "Daft Punk".into(), ..full });
    }
}
