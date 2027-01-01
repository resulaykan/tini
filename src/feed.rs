//! Raflı sayfalar: ana sayfa, keşfet, kitaplık, sanatçı, ruh hâli, geçmiş…
//!
//! YouTube Music bunların hepsini aynı parçalardan kuruyor: başlık, süzgeçler ve alt alta
//! raflar. Biz de hepsini tek türe (`Feed`) çeviriyoruz; yeni bir sayfa çoğunlukla
//! yalnızca yeni bir adres (`Link`) demek.

use serde_json::Value;

use crate::api::{Kind, Name, Playlist, Track};
use crate::parse::{
    SONG_LABELS, all, first, joined, names, page_type, parse_row, read_artist, split_dots, thumbnail,
};

/// Bir sayfanın adresi.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub id: String,
    pub params: Option<String>,
}

impl Link {
    pub fn new(id: &str) -> Self {
        Self { id: id.into(), params: None }
    }

    fn parse(endpoint: Option<&Value>) -> Option<Self> {
        let browse = &endpoint?["browseEndpoint"];
        Some(Self {
            id: browse["browseId"].as_str()?.to_owned(),
            params: browse["params"].as_str().map(str::to_owned),
        })
    }
}

/// Bir şeye tıklanınca ne açılacağı.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Song(Track),
    /// Çalma listesi ya da albüm.
    List(Playlist),
    Page(Link),
    /// Açık aramanın yalnızca bu türdeki sonuçları.
    Results(Kind),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub title: String,
    pub subtitle: String,
    /// `subtitle` içinde geçen adlar.
    pub names: Vec<Name>,
    pub thumb: Option<String>,
    pub target: Target,
}

impl Card {
    /// Sanatçı resimleri yuvarlak çizilir.
    pub fn is_artist(&self) -> bool {
        matches!(&self.target, Target::Page(link) if link.id.starts_with("UC"))
    }
}

impl From<Track> for Card {
    fn from(track: Track) -> Self {
        Self {
            title: track.title.clone(),
            subtitle: track.artist.clone(),
            names: track.credits(),
            thumb: track.thumb.clone(),
            target: Target::Song(track),
        }
    }
}

impl From<Playlist> for Card {
    fn from(list: Playlist) -> Self {
        Self {
            title: list.title.clone(),
            subtitle: list.subtitle.replace('\n', " • "),
            names: list.names.clone(),
            thumb: list.thumb.clone(),
            target: Target::List(list),
        }
    }
}

/// Ruh hâli ve tür düğmeleri.
#[derive(Clone, Debug, PartialEq)]
pub struct Tag {
    pub title: String,
    pub color: Option<[u8; 3]>,
    pub link: Link,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Items {
    Tracks(Vec<Track>),
    Cards(Vec<Card>),
    Tags(Vec<Tag>),
}

impl Items {
    pub fn len(&self) -> usize {
        match self {
            Self::Tracks(items) => items.len(),
            Self::Cards(items) => items.len(),
            Self::Tags(items) => items.len(),
        }
    }

    fn parse(contents: &Value) -> Self {
        let (mut tracks, mut cards, mut tags) = (Vec::new(), Vec::new(), Vec::new());
        for item in contents.as_array().into_iter().flatten() {
            if let Some(row) = item.get("musicResponsiveListItemRenderer") {
                match parse_row(row) {
                    Some(track) => tracks.push(track),
                    None => cards.extend(row_card(row)),
                }
            } else if let Some(card) = item.get("musicTwoRowItemRenderer") {
                cards.extend(parse_card(card));
            } else if let Some(button) = item.get("musicNavigationButtonRenderer") {
                tags.extend(parse_tag(button));
            }
        }
        if !cards.is_empty() {
            cards.extend(tracks.into_iter().map(Card::from));
            Self::Cards(cards)
        } else if !tags.is_empty() {
            Self::Tags(tags)
        } else {
            Self::Tracks(tracks)
        }
    }

    /// Aynı türdense `more`u sonuna ekler, değilse geri verir.
    fn absorb(&mut self, more: Self) -> Option<Self> {
        match (self, more) {
            (Self::Tracks(items), Self::Tracks(more)) => items.extend(more),
            (Self::Cards(items), Self::Cards(more)) => items.extend(more),
            (_, more) => return Some(more),
        }
        None
    }

    fn each_track(&mut self, change: &mut impl FnMut(&mut Track)) {
        match self {
            Self::Tracks(tracks) => tracks.iter_mut().for_each(change),
            Self::Cards(cards) => cards.iter_mut().for_each(|card| card.each_track(change)),
            Self::Tags(_) => {}
        }
    }
}

impl Card {
    fn each_track(&mut self, change: &mut impl FnMut(&mut Track)) {
        if let Target::Song(track) = &mut self.target {
            change(track);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shelf {
    pub title: String,
    /// Başlığa basınca açılan sayfa; `more`dan başkaysa ("Benzer: Tarkan").
    pub link: Option<Target>,
    /// Başlığın üstündeki küçük yazı.
    pub strapline: String,
    pub items: Items,
    /// Yana mı kayıyor, yoksa aşağı doğru mu diziliyor?
    pub sideways: bool,
    pub more: Option<Target>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chip {
    pub title: String,
    pub link: Link,
}

/// Sanatçı sayfasının tepesi.
#[derive(Clone, Debug, PartialEq)]
pub struct Header {
    pub title: String,
    pub about: String,
    pub thumb: Option<String>,
    /// Bütün şarkılarını karışık çalan ve benzerlerinden radyo yapan listeler.
    pub shuffle: Option<String>,
    pub radio: Option<String>,
    /// Hayatı.
    pub story: String,
    pub channel: Option<Channel>,
}

/// Sanatçının abone olunan kanalı.
#[derive(Clone, Debug, PartialEq)]
pub struct Channel {
    pub id: String,
    pub subscribed: bool,
    /// Abone sayısı: "7,25 Mn"
    pub count: String,
}

/// Aramanın en iyi sonucu; sanatçıysa birkaç şarkısıyla.
#[derive(Clone, Debug, PartialEq)]
pub struct Top {
    pub card: Card,
    pub tracks: Vec<Track>,
    pub shuffle: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Feed {
    pub header: Option<Header>,
    pub top: Option<Top>,
    pub title: String,
    pub chips: Vec<Chip>,
    pub shelves: Vec<Shelf>,
    /// Aşağı inince gelecek rafların anahtarı.
    pub next: Option<String>,
    /// Sayfa boşsa YouTube'un açıklaması.
    pub message: String,
}

impl Feed {
    pub fn parse(page: &Value) -> Self {
        let mut shelves = Vec::new();
        collect(page, &mut shelves);
        let header = first(page, "musicImmersiveHeaderRenderer").and_then(parse_header);
        let mut chips = Vec::new();
        all(page, "chipCloudChipRenderer", &mut chips);
        let message = first(page, "messageRenderer").map(|m| joined(m.pointer("/text/runs")));
        Self {
            header,
            top: None,
            title: first(page, "musicHeaderRenderer")
                .map(|h| joined(h.pointer("/title/runs")))
                .unwrap_or_default(),
            chips: chips.into_iter().filter_map(parse_chip).collect(),
            shelves,
            next: first(page, "nextContinuationData")
                .and_then(|data| data["continuation"].as_str())
                .map(str::to_owned),
            message: message.unwrap_or_default(),
        }
    }

    /// Sayfanın devamını ekler. Başlıksız gelen raf, sonuncunun devamıdır.
    pub fn append(&mut self, more: Self) {
        self.next = more.next;
        for mut shelf in more.shelves {
            if let Some(last) = self.shelves.last_mut().filter(|_| shelf.title.is_empty()) {
                match last.items.absorb(shelf.items) {
                    Some(items) => shelf.items = items,
                    None => continue,
                }
            }
            self.shelves.push(shelf);
        }
    }

    /// Uyan şarkıları raflardan çıkarır; boş kalan raf da gider.
    pub fn remove_tracks(&mut self, unwanted: impl Fn(&Track) -> bool) {
        for shelf in &mut self.shelves {
            if let Items::Tracks(tracks) = &mut shelf.items {
                tracks.retain(|track| !unwanted(track));
            }
        }
        self.shelves.retain(|shelf| shelf.items.len() > 0);
    }

    pub fn each_track(&mut self, change: &mut impl FnMut(&mut Track)) {
        if let Some(top) = &mut self.top {
            top.card.each_track(change);
            top.tracks.iter_mut().for_each(&mut *change);
        }
        self.shelves.iter_mut().for_each(|shelf| shelf.items.each_track(change));
    }
}

/// Rafları sayfadaki sıralarıyla toplar.
fn collect(node: &Value, out: &mut Vec<Shelf>) {
    match node {
        Value::Array(items) => items.iter().for_each(|item| collect(item, out)),
        Value::Object(map) => {
            for (name, value) in map {
                let shelf = match name.as_str() {
                    "musicCarouselShelfRenderer" => carousel(value),
                    "musicShelfRenderer" | "musicShelfContinuation" => {
                        let title = joined(value.pointer("/title/runs"));
                        let more = value.get("bottomEndpoint").and_then(|to| target(to, &title));
                        let items = Items::parse(&value["contents"]);
                        let strapline = String::new();
                        Shelf { title, link: None, strapline, items, sideways: false, more }
                    }
                    "gridRenderer" | "gridContinuation" => Shelf {
                        title: joined(value.pointer("/header/gridHeaderRenderer/title/runs")),
                        link: None,
                        strapline: String::new(),
                        items: Items::parse(&value["items"]),
                        sideways: false,
                        more: None,
                    },
                    _ => {
                        collect(value, out);
                        continue;
                    }
                };
                if shelf.items.len() > 0 {
                    out.push(shelf);
                }
            }
        }
        _ => {}
    }
}

fn carousel(shelf: &Value) -> Shelf {
    let header = &shelf["header"]["musicCarouselShelfBasicHeaderRenderer"];
    let title = joined(header.pointer("/title/runs"));
    let more = header.pointer("/moreContentButton/buttonRenderer/navigationEndpoint");
    let link = header.pointer("/title/runs/0/navigationEndpoint");
    Shelf {
        strapline: joined(header.pointer("/strapline/runs")),
        items: Items::parse(&shelf["contents"]),
        sideways: true,
        more: more.and_then(|to| target(to, &title)),
        link: link.and_then(|to| target(to, &title)),
        title,
    }
}

fn target(endpoint: &Value, title: &str) -> Option<Target> {
    Some(Target::of_page(Link::parse(Some(endpoint))?, title))
}

impl Target {
    /// Sayfa bir liste mi yoksa başka bir şey mi, kimliğinin başı söylüyor.
    pub fn of_page(link: Link, title: &str) -> Self {
        // Sırasıyla çalma listesi, albüm ve podcast.
        if ["VL", "MPREb_", "MPSP"].iter().any(|start| link.id.starts_with(start)) {
            return Self::List(Playlist { id: link.id, title: title.to_owned(), ..Playlist::default() });
        }
        // Kitaplıktaki sanatçı kendi şarkılarını açıyor; biz asıl sanatçı sayfasına gidiyoruz.
        let artist = link.id.strip_prefix("MPLA").map(Link::new);
        Self::Page(artist.unwrap_or(link))
    }
}

fn parse_card(card: &Value) -> Option<Card> {
    let title = joined(card.pointer("/title/runs"));
    let runs = card.pointer("/subtitle/runs").and_then(Value::as_array);
    let runs = runs.map(Vec::as_slice).unwrap_or_default();
    let subtitle = runs.iter().filter_map(|run| run["text"].as_str()).collect::<String>();
    let names = names(runs);
    let thumb = thumbnail(card.get("thumbnailRenderer"));
    let endpoint = card.get("navigationEndpoint")?;

    let target = if let Some(id) = endpoint.pointer("/watchEndpoint/videoId") {
        // "Şarkı • Volta Show ve Ximista" ya da "FSK • 4,3 Mn görüntüleme"
        let parts = split_dots(runs).collect::<Vec<_>>();
        let linked = |part: &&&[Value]| part.iter().any(|run| artist_link(run).is_some());
        let unlabeled = |part: &&&[Value]| !SONG_LABELS.contains(&part[0]["text"].as_str().unwrap_or(""));
        let artist = parts.iter().find(linked).or(parts.iter().find(unlabeled)).copied();
        let mut track = Track {
            id: id.as_str()?.to_owned(),
            title: title.clone(),
            thumb: thumb.clone(),
            ..Track::default()
        };
        read_artist(artist.unwrap_or_default(), &mut track);
        Target::Song(track)
    } else {
        match target(endpoint, &title)? {
            Target::List(list) => Target::List(Playlist {
                subtitle: subtitle.clone(),
                names: names.clone(),
                thumb: thumb.clone(),
                ..list
            }),
            other => other,
        }
    };
    Some(Card { title, subtitle, names, thumb, target })
}

/// Aramadaki albüm, sanatçı ve liste satırları.
pub fn row_card(row: &Value) -> Option<Card> {
    let column = |i: usize| {
        row.pointer(&format!("/flexColumns/{i}/musicResponsiveListItemFlexColumnRenderer/text/runs"))
    };
    let (title, subtitle) = (joined(column(0)), joined(column(1)));
    let names = column(1).and_then(Value::as_array).map(|runs| names(runs)).unwrap_or_default();
    let thumb = thumbnail(row.get("thumbnail"));
    let target = match target(row.get("navigationEndpoint")?, &title)? {
        Target::List(list) => {
            let (subtitle, names, thumb) = (subtitle.clone(), names.clone(), thumb.clone());
            Target::List(Playlist { subtitle, names, thumb, ..list })
        }
        other => other,
    };
    Some(Card { title, subtitle, names, thumb, target })
}

fn parse_tag(button: &Value) -> Option<Tag> {
    let color = button.pointer("/solid/leftStripeColor").and_then(Value::as_u64);
    Some(Tag {
        title: joined(button.pointer("/buttonText/runs")),
        color: color.map(|argb| [(argb >> 16) as u8, (argb >> 8) as u8, argb as u8]),
        link: Link::parse(button.get("clickCommand"))?,
    })
}

fn parse_chip(chip: &Value) -> Option<Chip> {
    let link = Link::parse(chip.get("navigationEndpoint"))?;
    link.params.is_some().then(|| Chip { title: joined(chip.pointer("/text/runs")), link })
}

pub fn parse_top(shelf: &Value) -> Option<Top> {
    let title = joined(shelf.pointer("/title/runs"));
    let endpoint = shelf.pointer("/title/runs/0/navigationEndpoint")?;
    let mut card = parse_card(&serde_json::json!({
        "title": shelf["title"], "subtitle": shelf["subtitle"], "navigationEndpoint": endpoint }))?;
    card.thumb = thumbnail(shelf.get("thumbnail"));
    match &mut card.target {
        Target::Song(track) => track.thumb.clone_from(&card.thumb),
        Target::List(list) => list.thumb.clone_from(&card.thumb),
        Target::Page(_) | Target::Results(_) => {}
    }
    let mut tracks = match Items::parse(&shelf["contents"]) {
        Items::Tracks(tracks) => tracks,
        _ => Vec::new(),
    };
    // Sanatçının altındaki şarkılarda adı tekrarlanmıyor.
    if let Target::Page(link) = &card.target {
        for track in tracks.iter_mut().filter(|track| track.artist_id.is_none()) {
            track.artist.clone_from(&title);
            track.artist_id = Some(link.id.clone());
        }
    }
    let mut lists = Vec::new();
    all(shelf.get("buttons")?, "watchPlaylistEndpoint", &mut lists);
    let shuffle = lists.first().and_then(|list| list["playlistId"].as_str()).map(str::to_owned);
    Some(Top { card, tracks, shuffle })
}

fn parse_header(header: &Value) -> Option<Header> {
    let list = |button: &str| {
        let path = format!("/{button}/buttonRenderer/navigationEndpoint/watchEndpoint/playlistId");
        Some(header.pointer(&path)?.as_str()?.to_owned())
    };
    Some(Header {
        title: joined(header.pointer("/title/runs")),
        about: joined(header.pointer("/monthlyListenerCount/runs")),
        thumb: thumbnail(header.get("thumbnail")),
        shuffle: list("playButton"),
        radio: list("startRadioButton"),
        story: joined(header.pointer("/description/runs")),
        channel: first(header, "subscribeButtonRenderer").and_then(|button| {
            Some(Channel {
                id: button["channelId"].as_str()?.to_owned(),
                subscribed: button["subscribed"] == true,
                count: joined(button.pointer("/subscriberCountText/runs")),
            })
        }),
    })
}

/// Yazı parçası bir sanatçıya gidiyorsa onun kimliği.
pub fn artist_link(run: &Value) -> Option<String> {
    let artist = matches!(
        page_type(run),
        Some("MUSIC_PAGE_TYPE_ARTIST" | "MUSIC_PAGE_TYPE_USER_CHANNEL")
    );
    let id = run.pointer("/navigationEndpoint/browseEndpoint/browseId")?.as_str()?;
    artist.then(|| id.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn runs(text: &str) -> Value {
        json!({ "runs": [{ "text": text }] })
    }

    fn card(title: &str, subtitle: Value, endpoint: Value) -> Value {
        json!({ "musicTwoRowItemRenderer": {
            "title": runs(title), "subtitle": { "runs": subtitle }, "navigationEndpoint": endpoint }})
    }

    #[test]
    fn shelves_keep_their_order_and_kind() {
        let browse = |id: &str| json!({ "browseEndpoint": { "browseId": id } });
        let song = json!({ "watchEndpoint": { "videoId": "abc" } });
        let page = json!({ "contents": [
            { "musicCarouselShelfRenderer": {
                "header": { "musicCarouselShelfBasicHeaderRenderer": {
                    "title": runs("Yeniden dinleyin"), "strapline": runs("BEN"),
                    "moreContentButton": { "buttonRenderer": { "navigationEndpoint": browse("FEmusic_x") }}}},
                "contents": [
                    card("Tek", json!([{ "text": "Şarkı" }, { "text": " • " }, { "text": "Volta" }]), song),
                    card("Liste", json!([{ "text": "Ben" }]), browse("VLPL1")),
                    card("Biri", json!([{ "text": "Sanatçı" }]), browse("UC1")),
                    card("Yeni liste", json!([]), json!({ "createPlaylistEndpoint": {} })),
                ]}},
            { "musicCarouselShelfRenderer": { "contents": [] }},
            { "gridRenderer": { "items": [{ "musicNavigationButtonRenderer": {
                "buttonText": runs("Uyku"), "solid": { "leftStripeColor": 0xffa4_c664u32 },
                "clickCommand": { "browseEndpoint": { "browseId": "FEm", "params": "p" }}}}]}},
        ]});
        let feed = Feed::parse(&page);
        assert_eq!(feed.shelves.len(), 2, "boş raf atılmalı");
        let shelf = &feed.shelves[0];
        assert_eq!((shelf.title.as_str(), shelf.strapline.as_str()), ("Yeniden dinleyin", "BEN"));
        assert_eq!(shelf.more, Some(Target::Page(Link::new("FEmusic_x"))));
        let Items::Cards(cards) = &shelf.items else { panic!("{shelf:?}") };
        assert_eq!(cards.len(), 3);
        assert!(matches!(&cards[0].target, Target::Song(t) if t.id == "abc" && t.artist == "Volta"));
        assert!(matches!(&cards[1].target, Target::List(l) if l.id == "VLPL1" && l.subtitle == "Ben"));
        assert!(cards[2].is_artist() && !cards[1].is_artist());
        let Items::Tags(tags) = &feed.shelves[1].items else { panic!() };
        assert_eq!(tags[0].color, Some([0xa4, 0xc6, 0x64]));
        assert_eq!(tags[0].link.params.as_deref(), Some("p"));
    }

    #[test]
    fn continuations_join_the_last_shelf() {
        let grid = |name: &str, title: &str| {
            let list = card(title, json!([]), json!({ "browseEndpoint": { "browseId": "VLPL1" } }));
            Feed::parse(&json!({ name: { "items": [list] }, "nextContinuationData": { "continuation": title }}))
        };
        let mut feed = grid("gridRenderer", "bir");
        feed.append(grid("gridContinuation", "iki"));
        assert_eq!((feed.shelves.len(), feed.shelves[0].items.len()), (1, 2));
        assert_eq!(feed.next.as_deref(), Some("iki"));
    }

    #[test]
    fn library_artists_open_the_real_page() {
        let endpoint = json!({ "browseEndpoint": { "browseId": "MPLAUC123" } });
        assert_eq!(target(&endpoint, ""), Some(Target::Page(Link::new("UC123"))));
    }
}
