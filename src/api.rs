//! YouTube Music'in web sitesinin kullandığı iç API ("InnerTube") ile konuşur.
//!
//! Resmi bir belgesi yok; site hangi JSON'u gönderip alıyorsa biz de onu yapıyoruz.
//! Bu dosya yalnızca soruyor; yanıtları `parse.rs` okuyor.

use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::{BuildHasher, Hasher};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::{Value, json};

use crate::feed::{Card, Feed, Link, Target};
use crate::links::Place;
use crate::login::Keeper;
use crate::lyrics::Lyrics;
use crate::parse::*;
use crate::session::{ORIGIN, Session};

/// Kendimizi sunucuya hangi uygulama olarak tanıttığımız: adı ve sürümü.
const WEB: (&str, &str) = ("WEB_REMIX", "1.20261201.01.00");
/// Zamanlı şarkı sözlerini yalnızca telefon uygulamasına veriyor.
const PHONE: (&str, &str) = ("ANDROID_MUSIC", "7.21.50");
/// Girişsiz dinleyene ses adreslerini karıştırmadan gönderiyor; yt-dlp de bunu kullanıyor.
const HEADSET: (&str, &str) = ("VISIONOS", "1.02");
/// "Beğendiğiniz müzikler" listesinin sabit kimliği.
pub const LIKED: &str = "VLLM";

/// Bir yazının içinde geçen, kendi sayfası olan ad: sanatçı, albüm, podcast…
#[derive(Clone, Debug, PartialEq)]
pub struct Name {
    pub text: String,
    /// Sayfasının kimliği.
    pub id: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    /// Sanatçının, birden çoksa ilkinin kimliği.
    pub artist_id: Option<String>,
    /// `artist` tek bir addan oluşmuyorsa ("A ve B") içindeki adlar.
    pub artists: Vec<Name>,
    pub album: Option<String>,
    pub album_id: Option<String>,
    pub seconds: Option<u32>,
    pub thumb: Option<String>,
    /// `None`: sayfada yazmıyordu.
    pub rating: Option<Rating>,
    /// Kitaplıkta mı? `None`: bilinmiyor ya da eklenemez (klip, podcast…).
    pub saved: Option<bool>,
    pub origin: Option<Origin>,
    /// Şarkının resmi video karşılığı (YouTube Music `counterpart`), varsa.
    pub video_id: Option<String>,
    /// Parçanın kendisi zaten bir müzik videosu mu (OMV/UGC)?
    pub is_video: bool,
}

impl Track {
    /// `artist` yazısının içinde geçen, sayfası olan adlar.
    pub fn credits(&self) -> Vec<Name> {
        let one = self.artist_id.iter().map(|id| Name { text: self.artist.clone(), id: id.clone() });
        if self.artists.is_empty() { one.collect() } else { self.artists.clone() }
    }
}

/// Satırı bulunduğu yerden çıkarmaya yarayan anahtar.
#[derive(Clone, Debug, PartialEq)]
pub enum Origin {
    /// Kendi çalma listemizdeki yeri.
    List(String),
    History(String),
}

/// Çalma listesi, albüm ya da podcast.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Playlist {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    /// `subtitle` içinde geçen adlar.
    pub names: Vec<Name>,
    pub thumb: Option<String>,
}

impl Playlist {
    pub fn is_album(&self) -> bool {
        self.id.starts_with("MPREb_")
    }
}

#[derive(Default)]
pub struct PlaylistPage {
    /// Sayfanın kendi başlığı; yalnızca ilk sayfada gelir.
    pub header: Option<(Playlist, Details)>,
    pub tracks: Vec<Track>,
    /// Liste 100 şarkıdan uzunsa sonraki sayfanın anahtarı.
    pub next: Option<String>,
}

/// Listeyle neler yapılabileceği; kendi sayfasından öğreniliyor.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    /// Çalma, paylaşma ve kitaplığa ekleme bununla yapılıyor; albümde sayfanın
    /// kimliğinden farklı.
    pub playlist: Option<String>,
    /// Kitaplıkta mı? Kendi listelerimizde yok.
    pub saved: Option<bool>,
    /// Bizim listemizse değiştirebileceğimiz alanlar.
    pub own: Option<Fields>,
}

/// Bir çalma listesinin kullanıcının yazdığı alanları.
#[derive(Clone, Debug, PartialEq)]
pub struct Fields {
    pub title: String,
    pub about: String,
    pub privacy: Privacy,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Privacy {
    Public,
    /// Yalnızca bağlantısı olan görür.
    Unlisted,
    Private,
}

impl Privacy {
    pub const ALL: [(Self, &str); 3] =
        [(Self::Private, "Gizli"), (Self::Unlisted, "Liste dışı"), (Self::Public, "Herkese açık")];

    pub fn code(self) -> &'static str {
        match self {
            Self::Public => "PUBLIC",
            Self::Unlisted => "UNLISTED",
            Self::Private => "PRIVATE",
        }
    }
}

/// "Listeye ekle" penceresindeki seçeneklerden biri.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub list: Playlist,
    /// Şarkı bu listede var mı?
    pub contains: bool,
    /// Ekleme ve çıkarma isteklerinin gövdesi; YouTube hazır veriyor.
    pub add: Value,
    pub remove: Option<Value>,
}

/// Radyonun havası: "Popüler", "Keşif", "Rock"…
#[derive(Clone, Debug, PartialEq)]
pub struct Station {
    pub title: String,
    pub list: String,
    pub params: Option<String>,
}

/// Aramada neyin arandığı.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    All,
    Songs,
    Videos,
    Albums,
    Artists,
    Playlists,
    Podcasts,
    Episodes,
    /// Yalnızca kullanıcının kitaplığında.
    Library,
}

impl Kind {
    pub const ALL: [(Self, &str); 9] = [
        (Self::All, "Tümü"),
        (Self::Songs, "Şarkılar"),
        (Self::Videos, "Videolar"),
        (Self::Albums, "Albümler"),
        (Self::Artists, "Sanatçılar"),
        (Self::Playlists, "Oynatma listeleri"),
        (Self::Podcasts, "Podcast'ler"),
        (Self::Episodes, "Bölümler"),
        (Self::Library, "Kitaplığım"),
    ];

    /// Sitenin süzgeç düğmelerinin gönderdiği değerler.
    fn params(self) -> Option<&'static str> {
        Some(match self {
            Self::All => return None,
            Self::Songs => "EgWKAQIIAWoKEAkQBRAKEAMQBA==",
            Self::Videos => "EgWKAQIQAWoSEAUQAxAOEAQQCRAKEBAQFRAR",
            Self::Albums => "EgWKAQIYAWoSEAUQAxAOEAQQCRAKEBAQFRAR",
            Self::Artists => "EgWKAQIgAWoSEAUQAxAOEAQQCRAKEBAQFRAR",
            Self::Playlists => "EgeKAQQoAEABahIQBRADEA4QBBAJEAoQEBAVEBE=",
            Self::Podcasts => "EgWKAQJQAWoSEAUQCRADEA4QBBAKEBAQFRAR",
            Self::Episodes => "EgWKAQJIAWoSEAUQCRADEA4QBBAKEBAQFRAR",
            Self::Library => "agIYBA==",
        })
    }
}

/// Arama kutusuna yazarken çıkanlar.
#[derive(Clone, Debug, PartialEq)]
pub enum Suggestion {
    Query { text: String, searched_before: bool },
    Card(Box<Card>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Profile {
    pub name: String,
    /// "@kullanici" gibi; kanalı olmayan hesapta boş.
    pub handle: String,
    pub photo: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rating {
    None,
    Liked,
    Disliked,
}

/// Çalan şarkının yanında gelenler.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Extras {
    /// Çalma sırası; radyo istendiyse benzer şarkılar.
    pub tracks: Vec<Track>,
    /// Sözlerin ve "Benzer" sekmesinin sayfa kimlikleri.
    pub lyrics: Option<String>,
    pub related: Option<String>,
    pub rating: Option<Rating>,
    pub stations: Vec<Station>,
}

#[derive(Debug)]
pub enum ApiError {
    /// Google oturumu artık geçerli değil.
    SignedOut,
    Other(String),
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SignedOut => f.write_str("Oturumun süresi dolmuş. Yeniden giriş yap."),
            Self::Other(e) => f.write_str(e),
        }
    }
}

/// Kopyalaması ucuz; her arka plan işi kendi kopyasını alır.
#[derive(Clone)]
pub struct Client {
    pub agent: ureq::Agent,
    pub login: Arc<Keeper>,
    /// Varsa 256 kbps iste.
    pub high_quality: bool,
    /// YouTube'un girişsiz gelene verdiği ziyaretçi numarası; alındıysa.
    visitor: Arc<Mutex<Option<String>>>,
}

impl Client {
    pub fn new(agent: ureq::Agent, login: Arc<Keeper>, high_quality: bool) -> Self {
        Self { agent, login, high_quality, visitor: Arc::default() }
    }
}

// Okuma istekleri
impl Client {
    pub fn search(&self, query: &str, kind: Kind) -> Result<Feed, ApiError> {
        let mut body = json!({ "query": query });
        if let Some(params) = kind.params() {
            body["params"] = json!(params);
        }
        let page = self.post("search", "", body)?;
        Ok(if kind == Kind::All { parse_mixed(&page) } else { Feed::parse(&page) })
    }

    pub fn more_results(&self, token: &str) -> Result<Feed, ApiError> {
        Ok(Feed::parse(&self.post("search", &continuation(token), json!({}))?))
    }

    /// Kutu boşken eski aramalar, doluyken tamamlamalar.
    pub fn suggest(&self, text: &str) -> Result<Vec<Suggestion>, ApiError> {
        let page = self.post("music/get_search_suggestions", "", json!({ "input": text }))?;
        Ok(parse_suggestions(&page))
    }

    /// Yapıştırılan bağlantıda ne var? Şarkı bir listenin içindense ikisi de gelir.
    pub fn look_up(&self, place: &Place) -> Result<Vec<Card>, ApiError> {
        let nothing = || ApiError::Other("Bu bağlantıda açılacak bir şey bulunamadı".into());
        match place {
            Place::Song { video, list } => thread::scope(|scope| {
                let list = list.as_deref().map(|list| scope.spawn(|| self.look_up(list)));
                let song = self.extras(Some(video), None)?.tracks.into_iter().next();
                let mut cards = vec![Card::from(song.ok_or_else(nothing)?)];
                // Listesi gizliyse şarkı yine açılsın.
                cards.extend(list.and_then(|list| list.join().ok()?.ok()).into_iter().flatten());
                Ok(cards)
            }),
            Place::Page(id) => match Target::of_page(Link::new(id), "") {
                Target::List(list) => {
                    let (header, _) = self.playlist(id)?.header.ok_or_else(nothing)?;
                    Ok(vec![Card::from(Playlist { id: list.id, ..header })])
                }
                target => {
                    let header = self.feed(&Link::new(id))?.header.ok_or_else(nothing)?;
                    let (title, thumb) = (header.title, header.thumb);
                    Ok(vec![Card { title, subtitle: "Sanatçı".into(), names: Vec::new(), thumb, target }])
                }
            },
            Place::Path(path) => {
                let body = json!({ "url": format!("{ORIGIN}/{path}") });
                let page = self.post("navigation/resolve_url", "", body)?;
                let id = page.pointer("/endpoint/browseEndpoint/browseId").and_then(Value::as_str);
                self.look_up(&Place::Page(id.ok_or_else(nothing)?.to_owned()))
            }
        }
    }

    /// Hesabın adı ve resmi. Premium olup olmadığını `resolver::has_premium` buluyor.
    pub fn profile(&self) -> Result<Profile, ApiError> {
        let page = self.post("account/account_menu", "", json!({}))?;
        let account = first(&page, "activeAccountHeaderRenderer").ok_or(ApiError::SignedOut)?;
        Ok(Profile {
            name: joined(account.pointer("/accountName/runs")),
            handle: joined(account.pointer("/channelHandle/runs")),
            photo: largest(account.pointer("/accountPhoto/thumbnails")),
        })
    }

    pub fn feed(&self, link: &Link) -> Result<Feed, ApiError> {
        let mut body = json!({ "browseId": link.id });
        if let Some(params) = &link.params {
            body["params"] = json!(params);
        }
        Ok(Feed::parse(&self.post("browse", "", body)?))
    }

    pub fn more_shelves(&self, token: &str) -> Result<Feed, ApiError> {
        Ok(Feed::parse(&self.post("browse", &continuation(token), json!({}))?))
    }

    /// Şarkının sırası, sözleri ve beğeni durumu. `list` verilirse o liste (ya da radyo) da gelir.
    pub fn extras(&self, video: Option<&str>, list: Option<&str>) -> Result<Extras, ApiError> {
        let mut body = json!({ "isAudioOnly": true });
        for (name, value) in [("videoId", video), ("playlistId", list)] {
            if let Some(value) = value {
                body[name] = json!(value);
            }
        }
        Ok(parse_extras(&self.post("next", "", body)?))
    }

    pub fn station(&self, station: &Station) -> Result<Extras, ApiError> {
        let mut body = json!({ "isAudioOnly": true, "playlistId": station.list });
        if let Some(params) = &station.params {
            body["params"] = json!(params);
        }
        Ok(parse_extras(&self.post("next", "", body)?))
    }

    /// Varsa hangi satırın ne zaman söylendiğiyle birlikte.
    pub fn lyrics(&self, id: &str) -> Result<Option<Lyrics>, ApiError> {
        let body = json!({ "browseId": id });
        // Telefon uygulaması gibi, girişsiz soruyoruz; çerezler yalnızca siteye gider.
        if let Ok(page) = self.send(PHONE, None, "browse", "", body.clone())
            && let Some(lyrics) = Lyrics::timed(&page)
        {
            return Ok(Some(lyrics));
        }
        Ok(Lyrics::plain(&self.post("browse", "", body)?))
    }

    /// Şarkıya emeği geçenler: "Yazar" -> "Thomas Bangalter\nGuy-Manuel…"
    pub fn credits(&self, video: &str) -> Result<Vec<(String, String)>, ApiError> {
        let body = json!({ "browseId": format!("MPTC{video}") });
        Ok(parse_credits(&self.post("browse", "", body)?))
    }

    /// Kitaplıktaki çalma listeleri; "Beğendiğiniz müzikler" her zaman başta.
    pub fn playlists(&self) -> Result<Vec<Playlist>, ApiError> {
        let body = json!({ "browseId": "FEmusic_liked_playlists" });
        let mut page = self.post("browse", "", body)?;
        if !is_signed_in(&page) {
            return Err(ApiError::SignedOut);
        }
        let mut playlists = parse_playlists(&page);
        // Bu sayfa eski tip devam anahtarı kullanıyor; adres satırında gidiyor.
        for _ in 0..40 {
            let Some(token) = first(&page, "nextContinuationData")
                .and_then(|data| data["continuation"].as_str())
                .map(str::to_owned)
            else {
                break;
            };
            page = self.post("browse", &continuation(&token), json!({}))?;
            playlists.extend(parse_playlists(&page));
        }

        let liked = match playlists.iter().position(|p| p.id == LIKED) {
            Some(at) => playlists.remove(at),
            None => Playlist {
                id: LIKED.into(),
                title: "Beğendiğiniz müzikler".into(),
                ..Playlist::default()
            },
        };
        playlists.insert(0, liked);
        Ok(playlists)
    }

    pub fn playlist(&self, id: &str) -> Result<PlaylistPage, ApiError> {
        Ok(parse_page(&self.post("browse", "", json!({ "browseId": id }))?))
    }

    pub fn next_page(&self, token: &str) -> Result<PlaylistPage, ApiError> {
        Ok(parse_page(&self.post("browse", "", json!({ "continuation": token }))?))
    }

    /// Listenin bütün sayfaları.
    pub fn whole_playlist(&self, id: &str) -> Result<Vec<Track>, ApiError> {
        let mut page = self.playlist(id)?;
        let mut tracks = std::mem::take(&mut page.tracks);
        while let Some(token) = page.next {
            page = self.next_page(&token)?;
            tracks.append(&mut page.tracks);
        }
        Ok(tracks)
    }

    /// Şarkının ses dosyaları. Adresleri karıştırılmış gelir, `solver` çözer.
    pub fn player(&self, id: &str, signature_timestamp: u32) -> Result<Value, ApiError> {
        let playback = json!({
            "html5Preference": "HTML5_PREF_WANTS",
            "signatureTimestamp": signature_timestamp,
        });
        let body = json!({
            "videoId": id,
            "contentCheckOk": true,
            "racyCheckOk": true,
            "playbackContext": { "contentPlaybackContext": playback },
        });
        self.post("player", "", body)
    }

    /// Şarkının girişsiz 128 kbps'lik ses dosyaları. Adresleri açık gelir, çözmek gerekmez.
    pub fn guest_player(&self, id: &str) -> Result<Value, ApiError> {
        let (name, version) = HEADSET;
        // Vermezse sebebini yt-dlp'nin hataları gibi İngilizce söylesin, ikisini aynı yer okuyor.
        let context = json!({ "client": {
            "clientName": name, "clientVersion": version, "hl": "en", "gl": "TR",
            "visitorData": self.visitor()? }});
        self.request(None, "player", "", json!({
            "context": context, "videoId": id, "contentCheckOk": true, "racyCheckOk": true }))
    }

    /// Siteyi ilk kez açan herkese verilen numara. Uygulama açık kaldıkça aynısı kullanılıyor.
    fn visitor(&self) -> Result<String, ApiError> {
        let mut visitor = self.visitor.lock().unwrap();
        if let Some(visitor) = &*visitor {
            return Ok(visitor.clone());
        }
        let page = self.send(WEB, None, "visitor_id", "", json!({}))?;
        let new = page.pointer("/responseContext/visitorData").and_then(Value::as_str);
        let new = new.ok_or_else(|| ApiError::Other("YouTube ziyaretçi numarası vermedi".into()))?;
        Ok(visitor.insert(new.to_owned()).clone())
    }
}

// Hesapta bir şey değiştiren istekler
impl Client {
    pub fn rate(&self, video: &str, rating: Rating) -> Result<(), ApiError> {
        let endpoint = match rating {
            Rating::None => "like/removelike",
            Rating::Liked => "like/like",
            Rating::Disliked => "like/dislike",
        };
        self.post(endpoint, "", json!({ "target": { "videoId": video } })).map(|_| ())
    }

    /// Şarkıyı kitaplığa ekler ya da çıkarır. Bunun anahtarı şarkının menüsünde geliyor
    /// ve uzun; her satırda saklamak yerine gerekince soruyoruz.
    pub fn save_track(&self, video: &str, saved: bool) -> Result<(), ApiError> {
        let page = self.post("next", "", json!({ "videoId": video, "isAudioOnly": true }))?;
        let token = library_token(&page, saved)
            .ok_or_else(|| ApiError::Other("Bu şarkı kitaplığa eklenemiyor".into()))?;
        self.feedback(&token)
    }

    /// Albümü, podcast'i ya da başkasının listesini kitaplığa ekler, çıkarır.
    pub fn save_list(&self, playlist: &str, saved: bool) -> Result<(), ApiError> {
        let endpoint = if saved { "like/like" } else { "like/removelike" };
        self.post(endpoint, "", json!({ "target": { "playlistId": playlist } })).map(|_| ())
    }

    pub fn subscribe(&self, channel: &str, on: bool) -> Result<(), ApiError> {
        let endpoint = if on { "subscription/subscribe" } else { "subscription/unsubscribe" };
        self.post(endpoint, "", json!({ "channelIds": [channel] })).map(|_| ())
    }

    /// Menülerdeki tek kullanımlık anahtarlar: kitaplığa ekle, geçmişten sil…
    pub fn feedback(&self, token: &str) -> Result<(), ApiError> {
        let page = self.post("feedback", "", json!({ "feedbackTokens": [token] }))?;
        match page.pointer("/feedbackResponses/0/isProcessed").and_then(Value::as_bool) {
            Some(false) => Err(refused()),
            _ => Ok(()),
        }
    }

    /// Şarkıların (ya da bir listenin) eklenebileceği listeler.
    pub fn choices(&self, what: &Addition) -> Result<Vec<Choice>, ApiError> {
        let body = match what {
            Addition::Videos(videos) => json!({ "videoIds": videos }),
            Addition::List(list) => json!({ "playlistId": list }),
        };
        Ok(parse_choices(&self.post("playlist/get_add_to_playlist", "", body)?))
    }

    /// `body`: `Choice` içinde hazır gelen istek.
    pub fn edit(&self, body: Value) -> Result<(), ApiError> {
        let page = self.post("browse/edit_playlist", "", body)?;
        match page["status"].as_str() {
            None | Some("STATUS_SUCCEEDED") => Ok(()),
            Some(_) => Err(refused()),
        }
    }

    fn edit_list(&self, list: &str, actions: Value) -> Result<(), ApiError> {
        self.edit(json!({ "playlistId": bare(list), "actions": actions }))
    }

    pub fn change_list(&self, list: &str, old: &Fields, new: &Fields) -> Result<(), ApiError> {
        let actions = changes(old, new);
        if actions.is_empty() { Ok(()) } else { self.edit_list(list, json!(actions)) }
    }

    pub fn remove_from_list(&self, list: &str, place: &str, video: &str) -> Result<(), ApiError> {
        let action = json!({
            "action": "ACTION_REMOVE_VIDEO", "setVideoId": place, "removedVideoId": video });
        self.edit_list(list, json!([action]))
    }

    /// Şarkıyı `before` yerindekinin önüne, o yoksa listenin sonuna taşır.
    pub fn move_in_list(&self, list: &str, place: &str, before: Option<&str>) -> Result<(), ApiError> {
        let mut action = json!({ "action": "ACTION_MOVE_VIDEO_BEFORE", "setVideoId": place });
        if let Some(before) = before {
            action["movedSetVideoIdSuccessor"] = json!(before);
        }
        self.edit_list(list, json!([action]))
    }

    /// Yeni liste açar, sayfasının kimliğini döner.
    pub fn create_list(&self, fields: &Fields, what: Option<&Addition>) -> Result<String, ApiError> {
        /// İlk istekte bu kadarı gider, gerisi parça parça eklenir.
        const PART: usize = 100;
        let mut body = json!({
            "title": fields.title,
            "description": fields.about,
            "privacyStatus": fields.privacy.code(),
        });
        let mut parts = match what {
            Some(Addition::Videos(videos)) => videos.chunks(PART),
            Some(Addition::List(list)) => {
                body["sourcePlaylistId"] = json!(list);
                [].chunks(PART)
            }
            None => [].chunks(PART),
        };
        if let Some(videos) = parts.next() {
            body["videoIds"] = json!(videos);
        }
        let page = self.post("playlist/create", "", body)?;
        let id = page["playlistId"].as_str().ok_or_else(refused)?;
        for videos in parts {
            let add = |video| json!({ "action": "ACTION_ADD_VIDEO", "addedVideoId": video });
            self.edit_list(id, videos.iter().map(add).collect())?;
        }
        Ok(format!("VL{id}"))
    }

    pub fn delete_list(&self, list: &str) -> Result<(), ApiError> {
        self.post("playlist/delete", "", json!({ "playlistId": bare(list) })).map(|_| ())
    }

    /// Şarkıyı hesabın dinleme geçmişine işler: sitenin çalmaya başlarken yaptığı bildirim.
    pub fn note_play(&self, video: &str) -> Result<(), ApiError> {
        let Some(session) = self.login.current() else { return Err(ApiError::SignedOut) };
        let page = self.player(video, 0)?;
        let url = page.pointer("/playbackTracking/videostatsPlaybackUrl/baseUrl");
        // Çerezleri göndereceğimiz adres gerçekten YouTube'un mu?
        let url = url.and_then(Value::as_str).filter(|url| is_youtube(url)).ok_or_else(refused)?;
        let (name, version) = WEB;
        let url = format!("{url}&ver=2&c={name}&cver={version}&cpn={}", playback_id());
        let request = signed(self.agent.get(url), &session);
        request.call().map(|_| ()).map_err(unreachable)
    }
}

/// "Listeye ekle" ile ne ekleniyor?
#[derive(Clone, Debug, PartialEq)]
pub enum Addition {
    Videos(Vec<String>),
    /// Bir albümün ya da listenin bütün şarkıları.
    List(String),
}

impl Client {
    /// Girişle sorar. Oturumun süresi dolmuşsa arkada yenileyip bir kez daha dener.
    fn post(&self, endpoint: &str, query: &str, body: Value) -> Result<Value, ApiError> {
        let Some(session) = self.login.current() else {
            return self.send(WEB, None, endpoint, query, body);
        };
        match self.send(WEB, Some(&session), endpoint, query, body.clone()) {
            Err(ApiError::SignedOut) => {
                let session = self.login.renew(&session).ok_or(ApiError::SignedOut)?;
                self.send(WEB, Some(&session), endpoint, query, body)
            }
            outcome => outcome,
        }
    }

    fn send(
        &self,
        (name, version): (&str, &str),
        session: Option<&Session>,
        endpoint: &str,
        query: &str,
        mut body: Value,
    ) -> Result<Value, ApiError> {
        body["context"] = json!({ "client": {
            "clientName": name, "clientVersion": version, "hl": "tr", "gl": "TR" }});
        self.request(session, endpoint, query, body)
    }

    fn request(
        &self,
        session: Option<&Session>,
        endpoint: &str,
        query: &str,
        body: Value,
    ) -> Result<Value, ApiError> {
        let url = format!("{ORIGIN}/youtubei/v1/{endpoint}?prettyPrint=false{query}");
        let mut request = self.agent.post(url).header("Origin", ORIGIN);
        if let Some(session) = session {
            request = signed(request, session);
        }
        let page: Value = request
            .send_json(body)
            .map_err(unreachable)?
            .body_mut()
            .read_json()
            .map_err(|e| ApiError::Other(format!("Yanıt okunamadı: {e}")))?;
        // Süresi dolan oturuma çoğu sayfa hata vermiyor, girişsiz hâlini gösteriyor.
        if session.is_some() && says_signed_out(&page) {
            return Err(ApiError::SignedOut);
        }
        Ok(page)
    }
}

fn signed<B>(request: ureq::RequestBuilder<B>, session: &Session) -> ureq::RequestBuilder<B> {
    request
        .header("Cookie", session.cookie_header())
        .header("Authorization", session.authorization())
        .header("X-Goog-AuthUser", "0")
}

fn unreachable(error: ureq::Error) -> ApiError {
    match error {
        ureq::Error::StatusCode(401) => ApiError::SignedOut,
        e => ApiError::Other(format!("YouTube Music'e ulaşılamadı: {e}")),
    }
}

fn refused() -> ApiError {
    ApiError::Other("YouTube bu değişikliği kabul etmedi".into())
}

/// Bazı sayfaların devamı gövdede değil, adres satırında isteniyor.
fn continuation(token: &str) -> String {
    format!("&ctoken={token}&continuation={token}&type=next")
}

/// Sayfaların kimliği "VL" ile başlar, listenin kendisininki başlamaz.
pub fn bare(list: &str) -> &str {
    list.strip_prefix("VL").unwrap_or(list)
}

/// Listenin yalnızca değişen alanları.
fn changes(old: &Fields, new: &Fields) -> Vec<Value> {
    let mut actions = Vec::new();
    if old.title != new.title {
        actions.push(json!({ "action": "ACTION_SET_PLAYLIST_NAME", "playlistName": new.title }));
    }
    if old.about != new.about {
        let action = "ACTION_SET_PLAYLIST_DESCRIPTION";
        actions.push(json!({ "action": action, "playlistDescription": new.about }));
    }
    if old.privacy != new.privacy {
        let privacy = new.privacy.code();
        actions.push(json!({ "action": "ACTION_SET_PLAYLIST_PRIVACY", "playlistPrivacy": privacy }));
    }
    actions
}

fn is_youtube(url: &str) -> bool {
    let host = url.strip_prefix("https://").and_then(|rest| rest.split(['/', '?', '#']).next());
    host.is_some_and(|host| host == "youtube.com" || host.ends_with(".youtube.com"))
}

/// Her çalışın 16 harflik rastgele numarası.
fn playback_id() -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    // `RandomState` her seferinde farklı başlar; ayrı bir rastgele sayı paketi gerekmiyor.
    let random = [(); 2].map(|()| RandomState::new().build_hasher().finish());
    let letters = random.iter().flat_map(|part| part.to_le_bytes());
    letters.map(|byte| char::from(LETTERS[usize::from(byte % 64)])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies_only_go_to_youtube() {
        assert!(is_youtube("https://s.youtube.com/api/stats/playback?x=1"));
        for bad in [
            "http://s.youtube.com/",
            "https://youtube.com.kotu.example/",
            "https://kotuyoutube.com/",
            "https://kotu.example/?https://s.youtube.com/",
        ] {
            assert!(!is_youtube(bad), "{bad}");
        }
    }

    #[test]
    fn playback_ids_differ() {
        let (one, two) = (playback_id(), playback_id());
        assert_eq!((one.len(), two.len()), (16, 16));
        assert_ne!(one, two);
    }

    #[test]
    fn only_changed_fields_are_sent() {
        let old = Fields { title: "Yol".into(), about: String::new(), privacy: Privacy::Private };
        assert!(changes(&old, &old).is_empty());
        let new = Fields { title: "Uzun yol".into(), privacy: Privacy::Public, ..old.clone() };
        let actions = changes(&old, &new);
        assert_eq!(actions.len(), 2);
        assert_eq!(actions[0]["playlistName"], "Uzun yol");
        assert_eq!(actions[1]["playlistPrivacy"], "PUBLIC");
        assert_eq!((bare("VLPL1"), bare("OLAK")), ("PL1", "OLAK"));
    }

    fn signed_out() -> Client {
        let login = Arc::new(Keeper::new(None));
        Client::new(crate::http_agent(), login, true)
    }

    /// Her tür bağlantı doğru yere gitmeli.
    #[test]
    #[ignore = "internet ister"]
    fn pasted_links_lead_somewhere() {
        let client = &signed_out();
        let look_up = |link: &str| client.look_up(&crate::links::read(link).unwrap());
        let list = "PLexq5cxhVyKITAzYcI7dRChk6K2P0NfMw";
        let both = format!("https://music.youtube.com/watch?v=4D7u5KF7SP8&list={list}");
        let cards = look_up(&both).unwrap();
        assert!(matches!(&cards[0].target, Target::Song(song) if song.id == "4D7u5KF7SP8" && !song.artist.is_empty()));
        assert!(matches!(&cards[1].target, Target::List(found) if found.id == format!("VL{list}")));
        for (link, artist) in [
            ("https://www.youtube.com/@tarkan", true),
            ("https://music.youtube.com/channel/UCnxZBLfmnZwjh8vSg6Kt-Dg", true),
            ("https://music.youtube.com/playlist?list=OLAK5uy_kNhM2yaBTOVwrcZJepB1C9P3-n5_Sfy5c", false),
            ("https://music.youtube.com/browse/MPREb_K8qWMWVqXGi", false),
        ] {
            let cards = look_up(link).unwrap();
            println!("{link}: {} / {}", cards[0].title, cards[0].subtitle);
            assert!(cards.len() == 1 && !cards[0].title.is_empty() && cards[0].thumb.is_some(), "{link}");
            assert_eq!(cards[0].is_artist(), artist, "{link}");
        }
        assert!(look_up("https://www.youtube.com/@boyle-bir-kanal-yoktur-9913").is_err());
        assert!(look_up("https://youtu.be/AAAAAAAAAAA").is_err());
    }

    /// 125 şarkılık herkese açık bir liste: iki sayfa, giriş gerekmez.
    #[test]
    #[ignore = "internet ister"]
    fn reads_a_long_public_playlist() {
        let client = signed_out();
        let one = client.playlist("VLPLexq5cxhVyKITAzYcI7dRChk6K2P0NfMw").unwrap();
        let two = client.next_page(one.next.as_deref().expect("ikinci sayfa yok")).unwrap();
        assert!(one.tracks.len() > 90 && two.tracks.len() > 10);
        assert!(two.next.is_none());
        assert!(one.tracks.iter().all(|t| t.seconds.is_some() && !t.artist.is_empty()));
        assert!(matches!(client.playlists(), Err(ApiError::SignedOut)));
    }

    /// Yazılardaki adların kaçı tıklanabiliyor? Oturum varsa hesabın sayfalarında da sayar;
    /// yalnızca sayıları yazar, hiçbir şeyi değiştirmez.
    #[test]
    #[ignore = "internet ister"]
    fn names_have_pages() {
        let session = Session::load();
        println!("oturum: {}", session.is_some());
        let client = &Client::new(crate::http_agent(), Arc::new(Keeper::new(session)), true);
        let count = |place: &str, feed: Feed| {
            for shelf in feed.shelves {
                let (mut songs, mut cards) = ([0; 4], [0; 4]);
                let mut add = |track: &Track| {
                    let named = track.credits().iter().all(|name| track.artist.contains(&name.text));
                    assert!(named, "ad yazıda geçmiyor");
                    songs[0] += 1;
                    songs[1] += usize::from(!track.credits().is_empty());
                    songs[2] += usize::from(track.artists.len() > 1);
                    songs[3] += usize::from(track.album_id.is_some());
                };
                match &shelf.items {
                    crate::feed::Items::Tracks(tracks) => tracks.iter().for_each(&mut add),
                    crate::feed::Items::Cards(list) => list.iter().for_each(|card| {
                        match &card.target {
                            Target::Song(track) => add(track),
                            Target::List(_) => {
                                cards[0] += 1;
                                cards[1] += usize::from(!card.names.is_empty());
                            }
                            _ => cards[2] += 1,
                        }
                        assert!(card.names.iter().all(|name| card.subtitle.contains(&name.text)));
                    }),
                    crate::feed::Items::Tags(_) => continue,
                }
                println!(
                    "{place:<9} şarkı {} (sanatçılı {}, çok sanatçılı {}, albümlü {}); liste {} (adlı {}), sayfa {}; başlığı açılıyor: {}",
                    songs[0], songs[1], songs[2], songs[3], cards[0], cards[1], cards[2],
                    shelf.link.is_some() || shelf.more.is_some(),
                );
            }
        };
        std::thread::scope(|scope| {
            scope.spawn(|| count("arama", client.search("ezhel murda", Kind::All).unwrap()));
            for (place, id) in [
                ("ana sayfa", "FEmusic_home"),
                ("keşfet", "FEmusic_explore"),
                ("geçmiş", "FEmusic_history"),
                ("kitaplık", crate::app::LIBRARY_SONGS),
            ] {
                scope.spawn(move || match client.feed(&Link::new(id)) {
                    Ok(feed) => count(place, feed),
                    Err(e) => println!("{place}: {e}"),
                });
            }
        });
    }

    /// Aramanın bütün türleri, devam sayfası, öneriler, radyo havaları ve zamanlı sözler.
    #[test]
    #[ignore = "internet ister"]
    fn everything_a_guest_can_read() {
        let client = &signed_out();
        std::thread::scope(|scope| {
            for (kind, name) in Kind::ALL.into_iter().filter(|(kind, _)| *kind != Kind::Library) {
                scope.spawn(move || {
                    let feed = client.search("daft punk", kind).unwrap();
                    let count = feed.shelves.iter().map(|shelf| shelf.items.len()).sum::<usize>();
                    assert!(count >= 5, "{name}: {count}");
                    assert_eq!(feed.top.is_some(), kind == Kind::All, "{name}");
                    if kind == Kind::Songs {
                        let more = client.more_results(&feed.next.expect("devamı yok")).unwrap();
                        assert!(more.shelves[0].items.len() > 5);
                    }
                });
            }
            scope.spawn(|| {
                let found = client.suggest("daft").unwrap();
                assert!(found.iter().any(|s| matches!(s, Suggestion::Query { .. })));
                assert!(found.iter().any(|s| matches!(s, Suggestion::Card(_))));
            });
            scope.spawn(|| {
                let id = "4D7u5KF7SP8";
                let extras = client.extras(Some(id), Some(&format!("RDAMVM{id}"))).unwrap();
                assert!(extras.stations.len() > 3 && extras.tracks.len() > 20);
                let other = client.station(&extras.stations[1]).unwrap();
                assert!(other.tracks.len() > 5);
                let lyrics = client.lyrics(&extras.lyrics.expect("söz sayfası yok")).unwrap().unwrap();
                assert!(lyrics.timed && lyrics.lines.len() > 20);
                assert!(!client.credits(id).unwrap().is_empty());
            });
        });
    }
}
