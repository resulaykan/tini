//! Arama kutusuna yapıştırılan YouTube bağlantılarını okur.

const HOSTS: [&str; 4] = ["music.youtube.com", "www.youtube.com", "youtube.com", "m.youtube.com"];
/// Paylaş düğmesinin verdiği kısa adres.
const SHORT: &str = "youtu.be";

/// Bağlantının gösterdiği yer.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// `list`: şarkı bir listenin içinden paylaşılmış.
    Song { video: String, list: Option<Box<Place>> },
    /// Kimliği belli bir liste, albüm ya da sanatçı sayfası.
    Page(String),
    /// Kimliği yazmıyor ("@tarkan" gibi), YouTube'a sormak gerekiyor.
    Path(String),
}

/// Aranacak bir söz değil de bağlantı mı?
pub fn is_link(text: &str) -> bool {
    let text = text.trim();
    let (host, _) = split(text);
    !text.contains(char::is_whitespace) && (without_scheme(text).len() < text.len() || is_ours(&host))
}

/// YouTube'un değilse ya da tanımadığımız bir sayfaysa `None`.
pub fn read(text: &str) -> Option<Place> {
    let (host, rest) = split(text.trim());
    if !is_ours(&host) {
        return None;
    }
    let (rest, _) = rest.split_once('#').unwrap_or((rest, ""));
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let field = |name: &str| {
        let value = query.split('&').find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='));
        value.filter(|value| is_id(value))
    };
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    let (first, second) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());

    let video = match first {
        _ if host == SHORT => Some(first),
        "watch" => field("v"),
        "shorts" | "live" | "embed" => Some(second),
        _ => None,
    };
    let list = field("list").and_then(list_page);
    if let Some(video) = video.filter(|video| video.len() == 11 && is_id(video)) {
        return Some(Place::Song { video: video.to_owned(), list: list.map(Box::new) });
    }
    match first {
        "watch" | "playlist" => list,
        "channel" | "browse" if is_id(second) => Some(Place::Page(second.to_owned())),
        "c" | "user" if !second.is_empty() => Some(Place::Path(format!("{first}/{second}"))),
        name if name.len() > 1 && name.starts_with('@') => Some(Place::Path(name.to_owned())),
        _ => None,
    }
}

fn list_page(list: &str) -> Option<Place> {
    // Albümün şarkı listesi; albümün kendi sayfasını YouTube söylüyor.
    if list.starts_with("OLAK5uy_") {
        return Some(Place::Path(format!("playlist?list={list}")));
    }
    // Radyolar dinleyene göre o an kuruluyor, sayfaları yok. Hazır karışıkların var.
    let radio = list.starts_with("RD") && !list.contains("AK5uy_");
    (!radio).then(|| Place::Page(if list.starts_with("VL") { list.to_owned() } else { format!("VL{list}") }))
}

fn is_id(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_ours(host: &str) -> bool {
    host == SHORT || HOSTS.contains(&host)
}

fn without_scheme(text: &str) -> &str {
    let scheme = ["https://", "http://"].into_iter().find(|scheme| {
        text.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    });
    &text[scheme.map_or(0, str::len)..]
}

/// Sunucu adı (küçük harfle) ve arkasından gelenler.
fn split(text: &str) -> (String, &str) {
    let text = without_scheme(text);
    let end = text.find(['/', '?', '#']).unwrap_or(text.len());
    (text[..end].to_ascii_lowercase(), &text[end..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(id: &str) -> Option<Place> {
        Some(Place::Page(id.into()))
    }

    fn song(list: Option<Place>) -> Option<Place> {
        Some(Place::Song { video: "4D7u5KF7SP8".into(), list: list.map(Box::new) })
    }

    #[test]
    fn reads_songs() {
        for link in [
            "https://music.youtube.com/watch?v=4D7u5KF7SP8&si=abc",
            "https://www.youtube.com/watch?app=desktop&v=4D7u5KF7SP8&t=42s",
            "youtu.be/4D7u5KF7SP8?si=abc",
            "HTTPS://YouTu.be/4D7u5KF7SP8",
            " https://youtube.com/shorts/4D7u5KF7SP8 ",
            // Radyosu dinleyene göre değişiyor; yalnızca şarkı kalsın.
            "https://music.youtube.com/watch?v=4D7u5KF7SP8&list=RDAMVM4D7u5KF7SP8",
        ] {
            assert!(is_link(link), "{link}");
            assert_eq!(read(link), song(None), "{link}");
        }
        let link = "https://www.youtube.com/watch?v=4D7u5KF7SP8&list=PL123_a-b&index=3";
        assert_eq!(read(link), song(page("VLPL123_a-b")));
    }

    #[test]
    fn reads_lists_albums_and_artists() {
        assert_eq!(read("https://music.youtube.com/playlist?list=PL12&si=x"), page("VLPL12"));
        assert_eq!(read("https://www.youtube.com/watch?list=PL12"), page("VLPL12"));
        assert_eq!(read("music.youtube.com/playlist?list=RDCLAK5uy_abc"), page("VLRDCLAK5uy_abc"));
        assert_eq!(read("https://music.youtube.com/browse/MPREb_1#x"), page("MPREb_1"));
        assert_eq!(read("https://music.youtube.com/channel/UC12?feature=share"), page("UC12"));
        let path = |path: &str| Some(Place::Path(path.into()));
        assert_eq!(read("https://www.youtube.com/@tarkan/videos"), path("@tarkan"));
        assert_eq!(read("https://www.youtube.com/c/tarkan"), path("c/tarkan"));
        let album = "https://music.youtube.com/playlist?list=OLAK5uy_ab";
        assert_eq!(read(album), path("playlist?list=OLAK5uy_ab"));
    }

    #[test]
    fn other_links_and_plain_words_are_left_alone() {
        for link in [
            "https://open.spotify.com/track/1",
            "https://youtube.com.kotu.example/watch?v=4D7u5KF7SP8",
            "https://music.youtube.com/",
            "https://www.youtube.com/watch?v=kisa",
            "https://music.youtube.com/playlist?list=RDAMVM4D7u5KF7SP8",
            "https://music.youtube.com/channel/a%22b",
        ] {
            assert!(is_link(link), "{link}");
            assert_eq!(read(link), None, "{link}");
        }
        for text in ["daft punk", "@tarkan", "youtube", "", "ağır ol bebek", "https://a b"] {
            assert!(!is_link(text), "{text}");
        }
    }
}
