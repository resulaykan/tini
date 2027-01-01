//! YouTube Music'in yanıtlarını kendi türlerimize çevirir.
//!
//! Yanıtlar çok derin olduğu için her alanı struct'a dökmek yerine `Value` içinde
//! ihtiyacımız olan yere iniyoruz.

use serde_json::Value;

use crate::api::{
    Choice, Details, Extras, Fields, Kind, Name, Origin, Playlist, PlaylistPage, Privacy, Rating, Station,
    Suggestion, Track,
};
use crate::feed::{Card, Feed, Items, Shelf, Target, Top, artist_link, parse_top, row_card};

/// Karışık sonuçlarda satır, türünün adıyla başlar: "Şarkı • Daft Punk • 4:02".
pub const SONG_LABELS: [&str; 3] = ["Şarkı", "Video", "Bölüm"];

pub fn is_signed_in(page: &Value) -> bool {
    signed_in_flag(page) == Some("1")
}

pub fn says_signed_out(page: &Value) -> bool {
    signed_in_flag(page) == Some("0")
}

/// Her yanıt, isteğin girişli sayılıp sayılmadığını da söyler.
fn signed_in_flag(page: &Value) -> Option<&str> {
    page.pointer("/responseContext/serviceTrackingParams")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|service| service["params"].as_array())
        .flatten()
        .find(|param| param["key"] == "logged_in")?["value"]
        .as_str()
}

/// Verilen adı taşıyan bütün düğümleri, iç içe olanlara inmeden toplar. Sabit bir yol
/// yazmadığımız için sayfa düzeni biraz değişse de çalışmaya devam eder.
pub fn all<'a>(node: &'a Value, name: &str, out: &mut Vec<&'a Value>) {
    match node {
        Value::Object(map) => match map.get(name) {
            Some(found) => out.push(found),
            None => map.values().for_each(|v| all(v, name, out)),
        },
        Value::Array(items) => items.iter().for_each(|v| all(v, name, out)),
        _ => {}
    }
}

pub fn first<'a>(node: &'a Value, name: &str) -> Option<&'a Value> {
    let mut found = Vec::new();
    all(node, name, &mut found);
    found.first().copied()
}

fn parse_tracks(root: &Value) -> Vec<Track> {
    let mut rows = Vec::new();
    all(root, "musicResponsiveListItemRenderer", &mut rows);
    let mut tracks = rows.into_iter().filter_map(parse_row).collect::<Vec<_>>();
    let mut episodes = Vec::new();
    all(root, "musicMultiRowListItemRenderer", &mut episodes);
    tracks.extend(episodes.into_iter().filter_map(parse_episode));
    tracks
}

/// Podcast bölümü; "sanatçı" yerinde yayın tarihi yazar.
fn parse_episode(row: &Value) -> Option<Track> {
    let length = row.pointer("/playbackProgress/musicPlaybackProgressRenderer/durationText/runs");
    Some(Track {
        id: row.pointer("/onTap/watchEndpoint/videoId")?.as_str()?.to_owned(),
        title: joined(row.pointer("/title/runs")),
        artist: joined(row.pointer("/subtitle/runs")),
        thumb: thumbnail(row.get("thumbnail")),
        seconds: parse_spoken_duration(&joined(length)),
        ..Track::default()
    })
}

pub fn parse_page(page: &Value) -> PlaylistPage {
    // Sayfanın altında "önerilenler" de olabilir; yalnızca listenin kendisine bak.
    let list = first(page, "musicPlaylistShelfRenderer").unwrap_or(page);
    let next = first(list, "continuationItemRenderer")
        .and_then(|item| first(item, "continuationCommand"))
        .and_then(|command| command["token"].as_str())
        .map(str::to_owned);
    let header = first(page, "musicResponsiveHeaderRenderer");
    let header = header.map(|header| (parse_list_header(header), parse_details(page, header)));
    let mut tracks = parse_tracks(list);
    // Albümde kapak ve sanatçı her satırda tekrarlanmaz, yalnızca başlıkta durur.
    if let Some(header) = first(page, "musicResponsiveHeaderRenderer") {
        let runs = header.pointer("/straplineTextOne/runs");
        let thumb = thumbnail(header.get("thumbnail"));
        let runs = runs.and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        for track in &mut tracks {
            if track.artist.is_empty() {
                read_artist(runs, track);
            }
            if track.thumb.is_none() {
                track.thumb.clone_from(&thumb);
            }
        }
    }
    PlaylistPage { header, tracks, next }
}

fn parse_list_header(header: &Value) -> Playlist {
    const LINES: [&str; 3] = ["straplineTextOne", "subtitle", "secondSubtitle"];
    let runs = |name: &str| header.pointer(&format!("/{name}/runs"));
    let part = |name: &str| joined(runs(name));
    let lines = LINES.into_iter().map(part).filter(|line| !line.is_empty());
    let linked = LINES.into_iter().filter_map(|name| runs(name)?.as_array());
    Playlist {
        id: String::new(),
        title: part("title"),
        subtitle: lines.collect::<Vec<_>>().join("\n"),
        names: linked.flat_map(|runs| names(runs)).collect(),
        thumb: thumbnail(header.get("thumbnail")),
    }
}

fn parse_details(page: &Value, header: &Value) -> Details {
    let mut toggles = Vec::new();
    all(header, "toggleButtonRenderer", &mut toggles);
    let save = toggles.into_iter().find(|toggle| is_bookmark(toggle));
    let target = save.and_then(|save| {
        save.pointer("/defaultServiceEndpoint/likeEndpoint/target/playlistId")?.as_str()
    });
    let play = first(header, "playNavigationEndpoint");
    let play = play.and_then(|to| to.pointer("/watchEndpoint/playlistId")?.as_str());
    // Kendi listemizin sayfasında bir de düzenleme formu geliyor.
    let own = first(page, "musicPlaylistEditHeaderRenderer").map(|form| Fields {
        title: joined(form.pointer("/title/runs")),
        about: first(header, "musicDescriptionShelfRenderer")
            .map(|shelf| joined(shelf.pointer("/description/runs")))
            .unwrap_or_default(),
        privacy: match form["privacy"].as_str() {
            Some("PUBLIC") => Privacy::Public,
            Some("UNLISTED") => Privacy::Unlisted,
            _ => Privacy::Private,
        },
    });
    Details {
        playlist: target.or(play).map(str::to_owned),
        saved: save.filter(|_| target.is_some()).map(|save| save["isToggled"] == true),
        own,
    }
}

/// "Kitaplığa ekle" düğmesi mi?
fn is_bookmark(toggle: &Value) -> bool {
    toggle.pointer("/defaultIcon/iconType").is_some_and(|icon| icon == "BOOKMARK_BORDER")
}

pub fn parse_extras(page: &Value) -> Extras {
    let panel = first(page, "playlistPanelRenderer");
    let rows = panel.and_then(|p| p["contents"].as_array()).into_iter().flatten();
    let tracks = rows.filter_map(|row| {
        // Klibi de olan şarkılar sarmalanmış gelir; asıl olan ilki, karşılığı klibi.
        let wrapper = row.get("playlistPanelVideoWrapperRenderer");
        let primary = wrapper.and_then(|w| w.get("primaryRenderer")).unwrap_or(row);
        let mut track = parse_queue_row(primary.get("playlistPanelVideoRenderer")?)?;
        if let Some(counterpart) = wrapper.and_then(|w| {
            w.pointer("/counterpart/0/counterpartRenderer/playlistPanelVideoRenderer/videoId")
                .and_then(Value::as_str)
        }) && counterpart != track.id
        {
            track.video_id = Some(counterpart.to_owned());
        }
        Some(track)
    });
    let mut links = Vec::new();
    all(page, "browseEndpoint", &mut links);
    let page_id = |prefix: &str| {
        let ids = links.iter().filter_map(|link| link["browseId"].as_str());
        ids.into_iter().find(|id| id.starts_with(prefix)).map(str::to_owned)
    };
    let mut chips = Vec::new();
    all(page, "chipCloudChipRenderer", &mut chips);
    Extras {
        tracks: tracks.collect(),
        lyrics: page_id("MPLYt"),
        related: page_id("MPTRt"),
        rating: first(page, "likeButtonRenderer").and_then(parse_rating),
        stations: chips.into_iter().filter_map(parse_station).collect(),
    }
}

fn parse_rating(button: &Value) -> Option<Rating> {
    Some(match button["likeStatus"].as_str()? {
        "LIKE" => Rating::Liked,
        "DISLIKE" => Rating::Disliked,
        _ => Rating::None,
    })
}

fn parse_station(chip: &Value) -> Option<Station> {
    let path = "/navigationEndpoint/queueUpdateCommand/fetchContentsCommand/watchEndpoint";
    let watch = chip.pointer(path)?;
    Some(Station {
        title: joined(chip.pointer("/text/runs")),
        list: watch["playlistId"].as_str()?.to_owned(),
        params: watch["params"].as_str().map(str::to_owned),
    })
}

fn parse_queue_row(row: &Value) -> Option<Track> {
    let video_type = row
        .pointer(
            "/navigationEndpoint/watchEndpoint/watchEndpointMusicSupportedConfigs/watchEndpointMusicConfig/musicVideoType",
        )
        .and_then(Value::as_str);
    let mut track = Track {
        id: row["videoId"].as_str()?.to_owned(),
        title: joined(row.pointer("/title/runs")),
        seconds: parse_duration(&joined(row.pointer("/lengthText/runs"))),
        thumb: largest(row.pointer("/thumbnail/thumbnails")),
        is_video: matches!(video_type, Some("MUSIC_VIDEO_TYPE_OMV" | "MUSIC_VIDEO_TYPE_UGC")),
        ..Track::default()
    };
    let details = row.pointer("/longBylineText/runs").and_then(Value::as_array);
    read_details(details.map(Vec::as_slice).unwrap_or_default(), &mut track);
    read_menu(row, &mut track);
    Some(track)
}

/// Satırın ⋮ menüsünden beğeniyi, kitaplıkta olup olmadığını ve silme anahtarını okur.
fn read_menu(row: &Value, track: &mut Track) {
    let menu = &row["menu"]["menuRenderer"];
    let buttons = menu["topLevelButtons"].as_array().into_iter().flatten();
    track.rating = buttons.filter_map(|b| parse_rating(&b["likeButtonRenderer"])).next();
    for item in menu["items"].as_array().into_iter().flatten() {
        let toggle = &item["toggleMenuServiceItemRenderer"];
        if is_bookmark(toggle) && toggle.get("defaultServiceEndpoint").is_some() {
            track.saved = Some(toggle["isToggled"] == true);
        }
        let service = &item["menuServiceItemRenderer"];
        let endpoint = &service["serviceEndpoint"];
        let edit = &endpoint["playlistEditEndpoint"]["actions"][0];
        let icon = service["icon"]["iconType"].as_str().unwrap_or_default();
        let token = endpoint["feedbackEndpoint"]["feedbackToken"].as_str();
        if edit["action"] == "ACTION_REMOVE_VIDEO" {
            track.origin = edit["setVideoId"].as_str().map(|id| Origin::List(id.to_owned()));
        } else if let Some(token) = token.filter(|_| icon.contains("HISTORY")) {
            track.origin = Some(Origin::History(token.to_owned()));
        }
    }
}

/// Çalan şarkıyı kitaplığa ekleyen ya da çıkaran anahtar.
pub fn library_token(page: &Value, saved: bool) -> Option<String> {
    let mut toggles = Vec::new();
    all(page, "toggleMenuServiceItemRenderer", &mut toggles);
    let toggle = toggles.into_iter().find(|toggle| is_bookmark(toggle))?;
    let name = if saved { "defaultServiceEndpoint" } else { "toggledServiceEndpoint" };
    Some(toggle[name]["feedbackEndpoint"]["feedbackToken"].as_str()?.to_owned())
}

pub fn parse_choices(page: &Value) -> Vec<Choice> {
    let mut options = Vec::new();
    all(page, "playlistAddToOptionRenderer", &mut options);
    let choices = options.into_iter().filter_map(|option| {
        // "Beğendiğim müzikler" de geliyor ama o liste değil, beğeni; onu menüden yapıyoruz.
        let add = option.pointer("/addToPlaylistServiceEndpoint/playlistEditEndpoint")?;
        let remove = option.pointer("/removeFromPlaylistServiceEndpoint/playlistEditEndpoint");
        let about = &option["shortBylineText"];
        let about = about["simpleText"].as_str().map_or_else(|| joined(about.get("runs")), str::to_owned);
        Some(Choice {
            list: Playlist {
                id: format!("VL{}", option["playlistId"].as_str()?),
                title: joined(option.pointer("/title/runs")),
                subtitle: about,
                names: Vec::new(),
                thumb: thumbnail(option.get("thumbnailRenderer")),
            },
            contains: option["containsSelectedVideos"] == "ALL",
            add: add.clone(),
            remove: remove.cloned(),
        })
    });
    choices.collect()
}

pub fn parse_credits(page: &Value) -> Vec<(String, String)> {
    let mut sections = Vec::new();
    all(page, "dismissableDialogContentSectionRenderer", &mut sections);
    let part = |section: &Value, name| joined(section.pointer(&format!("/{name}/runs")));
    sections.into_iter().map(|section| (part(section, "title"), part(section, "subtitle"))).collect()
}

pub fn parse_suggestions(page: &Value) -> Vec<Suggestion> {
    let sections = page["contents"].as_array().into_iter().flatten();
    let items = sections.filter_map(|section| {
        section.pointer("/searchSuggestionsSectionRenderer/contents")?.as_array()
    });
    let suggestions = items.flatten().filter_map(|item| {
        if let Some(row) = item.get("musicResponsiveListItemRenderer") {
            let card = match parse_row(row) {
                Some(track) => Card::from(track),
                None => row_card(row)?,
            };
            return Some(Suggestion::Card(Box::new(card)));
        }
        let (query, searched_before) = match item.get("searchSuggestionRenderer") {
            Some(query) => (query, false),
            None => (item.get("historySuggestionRenderer")?, true),
        };
        let text = joined(query.pointer("/suggestion/runs"));
        Some(Suggestion::Query { text, searched_before })
    });
    suggestions.collect()
}

/// "Tümü" aramasının sonuçları karışık sırada gelir; türlerine göre raflara ayırıyoruz.
pub fn parse_mixed(page: &Value) -> Feed {
    const GROUPS: [(Kind, &[&str]); 7] = [
        (Kind::Songs, &["Şarkı"]),
        (Kind::Videos, &["Video"]),
        (Kind::Albums, &["Albüm", "Single", "EP"]),
        (Kind::Artists, &["Sanatçı"]),
        (Kind::Playlists, &["Oynatma listesi"]),
        (Kind::Podcasts, &["Podcast"]),
        (Kind::Episodes, &["Bölüm"]),
    ];
    let mut rows = Vec::new();
    let mut sections = Vec::new();
    all(page, "itemSectionRenderer", &mut sections);
    sections.into_iter().for_each(|section| all(section, "musicResponsiveListItemRenderer", &mut rows));
    let label = |row: &Value| Some(runs(row, 1)?.as_array()?.first()?["text"].as_str()?.to_owned());
    let labels = rows.iter().map(|row| label(row).unwrap_or_default()).collect::<Vec<_>>();

    let shelves = GROUPS.into_iter().filter_map(|(kind, names)| {
        let ours = rows.iter().zip(&labels).filter(|(_, label)| names.contains(&label.as_str()));
        let mut tracks = Vec::new();
        let mut cards = Vec::new();
        for (row, _) in ours {
            match parse_row(row) {
                Some(track) => tracks.push(track),
                None => cards.extend(row_card(row)),
            }
        }
        let items = if cards.is_empty() { Items::Tracks(tracks) } else { Items::Cards(cards) };
        let (_, title) = Kind::ALL.into_iter().find(|(other, _)| *other == kind)?;
        (items.len() > 0).then(|| Shelf {
            title: title.into(),
            link: None,
            strapline: String::new(),
            sideways: matches!(items, Items::Cards(_)),
            items,
            more: Some(Target::Results(kind)),
        })
    });
    let top: Option<Top> = first(page, "musicCardShelfRenderer").and_then(parse_top);
    Feed { top, shelves: shelves.collect(), ..Feed::default() }
}

pub fn parse_playlists(page: &Value) -> Vec<Playlist> {
    let shelves = Feed::parse(page).shelves.into_iter();
    let cards = shelves.flat_map(|shelf| match shelf.items {
        Items::Cards(cards) => cards,
        _ => Vec::new(),
    });
    let lists = cards.filter_map(|Card { target, .. }| match target {
        Target::List(list) if !list.is_album() => Some(list),
        _ => None,
    });
    lists.collect()
}

/// Aramada ayrıntılar tek sütunda gelir ("Sanatçı • Albüm • 4:09"); çalma listelerinde
/// albüm üçüncü sütunda, süre ise sabit sütundadır.
pub fn parse_row(row: &Value) -> Option<Track> {
    if row["musicItemRendererDisplayPolicy"] == "MUSIC_ITEM_RENDERER_DISPLAY_POLICY_GREY_OUT" {
        return None; // kaldırılmış ya da bu ülkede kapalı şarkı
    }
    let id = row.pointer("/playlistItemData/videoId")?.as_str()?.to_owned();
    let title = joined(runs(row, 0));
    let mut track =
        Track { id, title, thumb: thumbnail(row.get("thumbnail")), ..Track::default() };
    let column = |i| runs(row, i).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    read_details(column(1), &mut track);
    // Üçüncü ya da dördüncü sütun dinlenme sayısı da olabilir; yalnızca albümse işimize yarar.
    if track.album.is_none()
        && let Some(album) = [column(2), column(3)].concat().iter().find(|run| is_album(run))
    {
        track.album = Some(text(album).to_owned());
        track.album_id = browse_id(album);
    }
    let fixed = "/fixedColumns/0/musicResponsiveListItemFixedColumnRenderer/text/runs";
    track.seconds = track.seconds.or_else(|| parse_duration(&joined(row.pointer(fixed))));
    read_menu(row, &mut track);
    Some(track)
}

/// "Sanatçı • Albüm • 4:09" satırını şarkının alanlarına dağıtır.
fn read_details(runs: &[Value], track: &mut Track) {
    let label = |part: &[Value]| part.len() == 1 && SONG_LABELS.contains(&text(&part[0]));
    let parts = split_dots(runs).enumerate();
    let parts = parts.skip_while(|(i, part)| *i == 0 && label(part)).map(|(_, part)| part);
    for (i, part) in parts.enumerate() {
        let joined = part.iter().map(text).collect::<String>();
        if let Some(seconds) = parse_duration(&joined) {
            track.seconds = Some(seconds);
        } else if let Some(album) = part.iter().find(|run| is_album(run)) {
            track.album = Some(joined);
            track.album_id = browse_id(album);
        } else if i == 0 {
            read_artist(part, track);
        }
    }
}

/// "Volta Show ve Ximista"
pub fn read_artist(runs: &[Value], track: &mut Track) {
    track.artist = runs.iter().map(text).collect();
    track.artist_id = runs.iter().find_map(artist_link);
    // Tek sanatçıda yazının tamamı onun adı, ayrıca saklamaya gerek yok.
    let single = runs.len() == 1 && track.artist_id.is_some();
    track.artists = if single { Vec::new() } else { names(runs) };
}

/// Yazının bir sayfaya giden parçaları.
pub fn names(runs: &[Value]) -> Vec<Name> {
    let name = |run: &Value| Some(Name { text: text(run).to_owned(), id: browse_id(run)? });
    runs.iter().filter_map(name).filter(|name| !name.text.trim().is_empty()).collect()
}

pub fn split_dots(runs: &[Value]) -> impl Iterator<Item = &[Value]> {
    runs.split(|run| text(run).trim() == "•").filter(|part| !part.is_empty())
}

fn is_album(run: &Value) -> bool {
    page_type(run) == Some("MUSIC_PAGE_TYPE_ALBUM")
}

fn browse_id(run: &Value) -> Option<String> {
    Some(run.pointer("/navigationEndpoint/browseEndpoint/browseId")?.as_str()?.to_owned())
}

fn runs(row: &Value, column: usize) -> Option<&Value> {
    row.pointer(&format!(
        "/flexColumns/{column}/musicResponsiveListItemFlexColumnRenderer/text/runs"
    ))
}

/// Parçalı yazıyı birleştirir: [{"text":"Get "},{"text":"Lucky"}] -> "Get Lucky"
pub fn joined(runs: Option<&Value>) -> String {
    runs.and_then(Value::as_array).into_iter().flatten().map(text).collect()
}

fn text(run: &Value) -> &str {
    run["text"].as_str().unwrap_or_default()
}

/// Aynı resmin birkaç boyu gelir, küçükten büyüğe. Bize ~120 piksel yeter.
pub fn thumbnail(renderer: Option<&Value>) -> Option<String> {
    largest(first(renderer?, "musicThumbnailRenderer")?.pointer("/thumbnail/thumbnails"))
}

pub fn largest(sizes: Option<&Value>) -> Option<String> {
    let sizes = sizes?.as_array()?;
    let enough = sizes.iter().find(|t| t["width"].as_u64().is_some_and(|w| w >= 110));
    Some(enough.or(sizes.last())?["url"].as_str()?.to_owned())
}

pub fn page_type(run: &Value) -> Option<&str> {
    run.pointer(
        "/navigationEndpoint/browseEndpoint/browseEndpointContextSupportedConfigs\
         /browseEndpointContextMusicConfig/pageType",
    )?
    .as_str()
}

/// "4:09" -> 249, "1:02:03" -> 3723. Saat biçiminde değilse `None`.
fn parse_duration(s: &str) -> Option<u32> {
    if !s.contains(':') {
        return None;
    }
    s.trim().split(':').try_fold(0u32, |total, part| {
        let n: u32 = part.parse().ok()?;
        total.checked_mul(60)?.checked_add(n)
    })
}

/// "1 sa. 7 dk. 8 sn." -> 4028; podcast bölümlerinin süresi böyle yazılıyor.
fn parse_spoken_duration(s: &str) -> Option<u32> {
    let words = s.split_whitespace().collect::<Vec<_>>();
    let parts = words.windows(2).filter_map(|pair| {
        let unit = match pair[1].trim_end_matches('.') {
            "sa" => 3600,
            "dk" => 60,
            "sn" => 1,
            _ => return None,
        };
        Some(pair[0].parse::<u32>().ok()?.saturating_mul(unit))
    });
    Some(parts.sum()).filter(|total| *total > 0)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn link(text: &str, kind: &str) -> Value {
        json!({ "text": text, "navigationEndpoint": { "browseEndpoint": {
            "browseEndpointContextSupportedConfigs": { "browseEndpointContextMusicConfig": {
                "pageType": format!("MUSIC_PAGE_TYPE_{kind}") }}}}})
    }

    fn plain(text: &str) -> Value {
        json!({ "text": text })
    }

    fn row(columns: Vec<Vec<Value>>) -> Value {
        let columns = columns.into_iter().map(|runs| {
            json!({ "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": runs }}})
        });
        json!({ "musicResponsiveListItemRenderer": {
            "playlistItemData": { "videoId": "4D7u5KF7SP8" },
            "flexColumns": columns.collect::<Vec<_>>(),
            "thumbnail": { "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [
                { "url": "kucuk", "width": 60 }, { "url": "orta", "width": 120 },
                { "url": "dev", "width": 544 }]}}},
        }})
    }

    fn get_lucky() -> Track {
        Track {
            id: "4D7u5KF7SP8".into(),
            title: "Get Lucky".into(),
            artist: "Daft Punk ve Nile Rodgers".into(),
            album: Some("Random Access Memories".into()),
            seconds: Some(370),
            thumb: Some("orta".into()),
            ..Track::default()
        }
    }

    #[test]
    fn search_row() {
        let page = json!([row(vec![
            vec![plain("Get Lucky")],
            vec![
                link("Daft Punk", "ARTIST"),
                plain(" ve "),
                link("Nile Rodgers", "ARTIST"),
                plain(" • "),
                link("Random Access Memories", "ALBUM"),
                plain(" • "),
                plain("6:10"),
            ],
            vec![plain("1,9 Mr dinlenme")],
        ])]);
        assert_eq!(parse_tracks(&page), [get_lucky()]);
    }

    #[test]
    fn playlist_page() {
        let mut song = row(vec![
            vec![plain("Get Lucky")],
            vec![link("Daft Punk ve Nile Rodgers", "ARTIST")],
            vec![link("Random Access Memories", "ALBUM")],
        ]);
        song["musicResponsiveListItemRenderer"]["fixedColumns"] = json!([
            { "musicResponsiveListItemFixedColumnRenderer": { "text": { "runs": [{ "text": "6:10" }]}}}]);
        let mut removed = song.clone();
        removed["musicResponsiveListItemRenderer"]["musicItemRendererDisplayPolicy"] =
            json!("MUSIC_ITEM_RENDERER_DISPLAY_POLICY_GREY_OUT");
        let more = json!({ "continuationItemRenderer": { "continuationEndpoint": {
            "continuationCommand": { "token": "DEVAM" }}}});

        let page = parse_page(&json!({
            "musicPlaylistShelfRenderer": { "contents": [song, removed, more] },
            "oneriler": [row(vec![vec![plain("Öneri")]])],
        }));
        assert_eq!(page.tracks, [get_lucky()]);
        assert_eq!(page.next.as_deref(), Some("DEVAM"));
    }

    #[test]
    fn library_cards() {
        let card = |id: &str, title: &str| {
            json!({ "musicTwoRowItemRenderer": {
                "title": { "runs": [{ "text": title }] },
                "navigationEndpoint": { "browseEndpoint": { "browseId": id }}}})
        };
        let new = json!({ "musicTwoRowItemRenderer": { "title": { "runs": [{ "text": "Yeni" }]}}});
        let items = [new, card("VLPL1", "Yol"), card("MPREb_1", "Albüm")];
        let lists = parse_playlists(&json!({ "gridRenderer": { "items": items } }));
        let expected = Playlist { id: "VLPL1".into(), title: "Yol".into(), ..Playlist::default() };
        assert_eq!(lists, [expected]);
    }

    #[test]
    fn album_rows_borrow_from_the_header() {
        let mut song = row(vec![vec![plain("Get Lucky")], vec![], vec![plain("1,9 Mr dinlenme")]]);
        song["musicResponsiveListItemRenderer"]["thumbnail"] = Value::Null;
        let thumb = json!({ "musicThumbnailRenderer": { "thumbnail": { "thumbnails": [
            { "url": "kapak", "width": 544 }]}}});
        let page = parse_page(&json!({
            "header": { "musicResponsiveHeaderRenderer": {
                "title": { "runs": [plain("Random Access Memories")] },
                "subtitle": { "runs": [plain("Albüm"), plain(" • "), plain("2013")] },
                "straplineTextOne": { "runs": [link("Daft Punk", "ARTIST")] },
                "thumbnail": thumb }},
            "musicShelfRenderer": { "contents": [song] },
        }));
        assert_eq!(page.header.unwrap().0.subtitle, "Daft Punk\nAlbüm • 2013");
        assert_eq!(page.tracks[0].artist, "Daft Punk");
        assert_eq!(page.tracks[0].thumb.as_deref(), Some("kapak"));
        assert_eq!(page.tracks[0].album, None);
    }

    #[test]
    fn queue_and_extras() {
        let song = |id: &str| json!({ "playlistPanelVideoRenderer": {
            "videoId": id, "title": { "runs": [plain("Ad")] },
            "lengthText": { "runs": [plain("6:10")] },
            "longBylineText": { "runs": [
                link("Daft Punk", "ARTIST"), plain(" • "), link("RAM", "ALBUM"), plain(" • "),
                plain("2013")] }}});
        let extras = parse_extras(&json!({
            "tabs": [{ "browseEndpoint": { "browseId": "MPLYt_1" }},
                     { "browseEndpoint": { "browseId": "MPTRt_1" }}],
            "playlistPanelRenderer": { "contents": [song("a"),
                { "playlistPanelVideoWrapperRenderer": {
                    "primaryRenderer": song("b"), "counterpart": [song("klip")] }}]},
            "likeButtonRenderer": { "likeStatus": "LIKE" },
        }));
        let ids = extras.tracks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>();
        assert_eq!(ids, ["a", "b"]);
        let track = &extras.tracks[0];
        assert_eq!((track.artist.as_str(), track.seconds), ("Daft Punk", Some(370)));
        assert_eq!(track.album.as_deref(), Some("RAM"));
        assert_eq!(extras.lyrics.as_deref(), Some("MPLYt_1"));
        assert_eq!(extras.related.as_deref(), Some("MPTRt_1"));
        assert_eq!(extras.rating, Some(Rating::Liked));
    }

    #[test]
    fn signed_in_flag() {
        let page = |value: &str| {
            json!({ "responseContext": { "serviceTrackingParams": [
                { "service": "X" },
                { "params": [{ "key": "logged_in", "value": value }]}]}})
        };
        assert!(is_signed_in(&page("1")));
        assert!(!is_signed_in(&page("0")));
        assert!(!is_signed_in(&json!({})));
        assert!(says_signed_out(&page("0")) && !says_signed_out(&json!({})));
    }

    #[test]
    fn row_menus() {
        let remove = json!({ "menuServiceItemRenderer": {
            "icon": { "iconType": "REMOVE_FROM_PLAYLIST" },
            "serviceEndpoint": { "playlistEditEndpoint": { "actions": [
                { "action": "ACTION_REMOVE_VIDEO", "setVideoId": "YER", "removedVideoId": "x" }]}}}});
        let forget = json!({ "menuServiceItemRenderer": {
            "icon": { "iconType": "REMOVE_FROM_HISTORY" },
            "serviceEndpoint": { "feedbackEndpoint": { "feedbackToken": "SIL" }}}});
        // Ana sayfadaki "ilgilenmiyorum" da bir geri bildirim anahtarı; geçmişten silme sanma.
        let dislike = json!({ "menuServiceItemRenderer": {
            "icon": { "iconType": "NOT_INTERESTED" },
            "serviceEndpoint": { "feedbackEndpoint": { "feedbackToken": "BASKA" }}}});
        let save = json!({ "toggleMenuServiceItemRenderer": {
            "defaultIcon": { "iconType": "BOOKMARK_BORDER" }, "isToggled": true,
            "defaultServiceEndpoint": { "feedbackEndpoint": { "feedbackToken": "EKLE" }},
            "toggledServiceEndpoint": { "feedbackEndpoint": { "feedbackToken": "CIKAR" }}}});
        let track = |items: Value| {
            let mut song = row(vec![vec![plain("Get Lucky")]]);
            song["musicResponsiveListItemRenderer"]["menu"] = json!({ "menuRenderer": {
                "items": items,
                "topLevelButtons": [{ "likeButtonRenderer": { "likeStatus": "LIKE" }}]}});
            parse_tracks(&song).remove(0)
        };
        let ours = track(json!([save, remove]));
        assert_eq!((ours.rating, ours.saved), (Some(Rating::Liked), Some(true)));
        assert_eq!(ours.origin, Some(Origin::List("YER".into())));
        assert_eq!(track(json!([forget])).origin, Some(Origin::History("SIL".into())));
        assert_eq!(track(json!([dislike])).origin, None);
        assert_eq!(library_token(&save_page(&save), true).as_deref(), Some("EKLE"));
        assert_eq!(library_token(&save_page(&save), false).as_deref(), Some("CIKAR"));
    }

    fn save_page(item: &Value) -> Value {
        json!({ "menu": [item] })
    }

    #[test]
    fn playlist_choices() {
        let edit = |action: &str| json!({ "playlistEditEndpoint": {
            "playlistId": "PL1", "actions": [{ "action": action }]}});
        let page = json!({ "options": [
            { "playlistAddToOptionRenderer": { "playlistId": "LM",
                "addToPlaylistServiceEndpoint": { "likeEndpoint": {} }}},
            { "playlistAddToOptionRenderer": { "playlistId": "PL1", "containsSelectedVideos": "ALL",
                "title": { "runs": [plain("Yol")] },
                "shortBylineText": { "runs": [plain("7"), plain(" parça")] },
                "addToPlaylistServiceEndpoint": edit("EKLE"),
                "removeFromPlaylistServiceEndpoint": edit("CIKAR") }}]});
        let choices = parse_choices(&page);
        assert_eq!(choices.len(), 1);
        let choice = &choices[0];
        assert_eq!((choice.list.id.as_str(), choice.list.subtitle.as_str()), ("VLPL1", "7 parça"));
        assert!(choice.contains);
        assert_eq!(choice.add["actions"][0]["action"], "EKLE");
        assert_eq!(choice.remove.as_ref().unwrap()["actions"][0]["action"], "CIKAR");
    }

    #[test]
    fn own_lists_can_be_edited() {
        let header = json!({ "musicResponsiveHeaderRenderer": {
            "title": { "runs": [plain("Yol")] },
            "description": { "musicDescriptionShelfRenderer": {
                "description": { "runs": [plain("Uzun yol için")] }}}}});
        let form = json!({ "musicPlaylistEditHeaderRenderer": {
            "title": { "runs": [plain("Yol")] }, "privacy": "UNLISTED" }});
        let (_, details) = parse_page(&json!([header, form])).header.unwrap();
        let own = details.own.unwrap();
        assert_eq!((own.title.as_str(), own.about.as_str()), ("Yol", "Uzun yol için"));
        assert_eq!((own.privacy, details.saved), (Privacy::Unlisted, None));

        let album = json!({ "musicResponsiveHeaderRenderer": { "buttons": [
            { "toggleButtonRenderer": {
                "defaultIcon": { "iconType": "BOOKMARK_BORDER" }, "isToggled": false,
                "defaultServiceEndpoint": { "likeEndpoint": {
                    "target": { "playlistId": "OLAK1" }}}}}]}});
        let (_, details) = parse_page(&album).header.unwrap();
        assert_eq!(details, Details {
            playlist: Some("OLAK1".into()), saved: Some(false), own: None });
    }

    #[test]
    fn mixed_results_are_grouped() {
        let section = |row: Value| json!({ "itemSectionRenderer": { "contents": [row] }});
        let song = |label: &str| section(row(vec![
            vec![plain("Get Lucky")],
            vec![plain(label), plain(" • "), link("Daft Punk", "ARTIST")]]));
        let mut album = row(vec![vec![plain("RAM")], vec![plain("Albüm"), plain(" • "), plain("2013")]]);
        let item = &mut album["musicResponsiveListItemRenderer"];
        item["playlistItemData"] = Value::Null;
        item["navigationEndpoint"] = json!({ "browseEndpoint": { "browseId": "MPREb_1" }});
        let feed = parse_mixed(&json!([song("Şarkı"), section(album), song("Video"), song("Şarkı")]));
        let found = feed.shelves.iter().map(|s| (s.title.as_str(), s.items.len())).collect::<Vec<_>>();
        assert_eq!(found, [("Şarkılar", 2), ("Videolar", 1), ("Albümler", 1)]);
        let Items::Tracks(songs) = &feed.shelves[0].items else { panic!() };
        assert_eq!(songs[0].artist, "Daft Punk", "türün adı sanatçı sanılmamalı");
        assert_eq!(feed.shelves[2].more, Some(Target::Results(Kind::Albums)));
    }

    #[test]
    fn search_suggestions() {
        let query = |name: &str, text: &str| json!({ name: { "suggestion": { "runs": [plain(text)] }}});
        let page = json!({ "contents": [{ "searchSuggestionsSectionRenderer": { "contents": [
            query("historySuggestionRenderer", "daft"),
            query("searchSuggestionRenderer", "daft punk"),
            row(vec![vec![plain("Get Lucky")]]),
        ]}}]});
        let found = parse_suggestions(&page);
        let query = |text: &str, searched_before| Suggestion::Query { text: text.into(), searched_before };
        assert_eq!(found[..2], [query("daft", true), query("daft punk", false)]);
        assert!(matches!(&found[2], Suggestion::Card(card) if card.title == "Get Lucky"));
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("4:09"), Some(249));
        assert_eq!(parse_duration("1:02:03"), Some(3723));
        assert_eq!(parse_duration("1975"), None);
        assert_eq!(parse_duration("Re: Stacks"), None);
        assert_eq!(parse_spoken_duration(" • 7 dk. 8 sn."), Some(428));
        assert_eq!(parse_spoken_duration("1 sa. 2 dk."), Some(3720));
        assert_eq!(parse_spoken_duration("483 görüntüleme"), None);
    }

    #[test]
    fn counterpart_video_id_is_extracted_from_wrapper() {
        let page = json!({
            "playlistPanelRenderer": {
                "contents": [{
                    "playlistPanelVideoWrapperRenderer": {
                        "primaryRenderer": {
                            "playlistPanelVideoRenderer": {
                                "videoId": "ATV_123",
                                "title": { "runs": [plain("Instant Crush")] },
                                "lengthText": { "runs": [plain("5:37")] }
                            }
                        },
                        "counterpart": [{
                            "counterpartRenderer": {
                                "playlistPanelVideoRenderer": {
                                    "videoId": "OMV_456"
                                }
                            }
                        }]
                    }
                }]
            }
        });
        let extras = parse_extras(&page);
        assert_eq!(extras.tracks.len(), 1);
        assert_eq!(extras.tracks[0].id, "ATV_123");
        assert_eq!(extras.tracks[0].video_id.as_deref(), Some("OMV_456"));
        assert!(!extras.tracks[0].is_video);
    }

    #[test]
    fn music_video_type_flags_real_videos() {
        let row = |id: &str, kind: &str| json!({
            "playlistPanelVideoRenderer": {
                "videoId": id,
                "title": { "runs": [plain("Test")] },
                "navigationEndpoint": {
                    "watchEndpoint": {
                        "watchEndpointMusicSupportedConfigs": {
                            "watchEndpointMusicConfig": { "musicVideoType": kind }
                        }
                    }
                }
            }
        });
        let page = json!({
            "playlistPanelRenderer": {
                "contents": [
                    row("A", "MUSIC_VIDEO_TYPE_OMV"),
                    row("B", "MUSIC_VIDEO_TYPE_UGC"),
                    row("C", "MUSIC_VIDEO_TYPE_ATV")
                ]
            }
        });
        let tracks = parse_extras(&page).tracks;
        assert_eq!(tracks.iter().map(|t| t.is_video).collect::<Vec<_>>(), [true, true, false]);
    }
}
