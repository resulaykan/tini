//! Kapanınca unutulmaması gerekenler: sıra, şarkının saniyesi ve pencerenin yeri.
//!
//! İki dosyada duruyor. Şarkının saniyesi çalarken durmadan değişiyor ama bir satırlık;
//! sıra uzun olabilir ama ancak değişince yazılıyor. Windows kapanırken programlara haber
//! vermeden kapattığı için kaydetmeyi çıkışa bırakmıyoruz, çalarken birkaç saniyede bir
//! yapıyoruz.

use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::api::{Name, Track};

const QUEUE: &str = "sira.json";
const PLACE: &str = "kalinan_yer.json";
/// Çalanın öncesinden ve sonrasından en çok bu kadar şarkı hatırlanır.
const KEEP: [usize; 2] = [100, 900];

/// Pencerenin ekrandaki hâli.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    /// Ekran ölçeğinden bağımsız boyu; ekranı kaplıyorsa küçültülünce alacağı boy.
    pub size: [f64; 2],
    pub position: Option<[i32; 2]>,
    pub maximized: bool,
}

/// Nerede kalmıştık?
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    /// Çalan şarkının sıradaki yeri ve kimliği.
    pub current: usize,
    pub id: String,
    pub second: f64,
    /// Bu şarkının şimdiye kadar dinlenen saniyesi; istatistikler için.
    pub listened: f64,
    pub window: Option<Window>,
}

pub struct Memory {
    folder: PathBuf,
    /// En son yazılanlar; aynısı yeniden yazılmasın.
    queue: u64,
    place: Place,
}

impl Memory {
    /// Hatırlananları okur. Dosyalar yoksa ya da bozuksa boş başlar.
    pub fn open(folder: PathBuf) -> (Self, Vec<Track>, Place) {
        let read = |name: &str| {
            let text = fs::read_to_string(folder.join(name)).unwrap_or_default();
            serde_json::from_str::<Value>(&text).unwrap_or_default()
        };
        let queue = read(QUEUE);
        let queue = queue.as_array().into_iter().flatten().filter_map(track).collect::<Vec<_>>();
        let mut place = place(&read(PLACE));
        // İki dosya birbirini tutmuyorsa şarkıyı kimliğinden bul.
        if queue.get(place.current).is_none_or(|track| track.id != place.id) {
            let found = queue.iter().position(|track| track.id == place.id);
            if found.is_none() {
                (place.second, place.listened) = (0.0, 0.0);
            }
            place.current = found.unwrap_or(0);
        }
        let memory = Self { folder, queue: hash(&queue), place: place.clone() };
        (memory, queue, place)
    }

    /// Değişen bir şey varsa yazar. Yazılamazsa yapacak bir şey yok; bir sonrakinde denenir.
    pub fn save(&mut self, queue: &[Track], place: Place) {
        let from = place.current.saturating_sub(KEEP[0]);
        let queue = &queue[from..queue.len().min(place.current + KEEP[1])];
        let place = Place { current: place.current - from, ..place };
        let hash = hash(queue);
        if hash != self.queue {
            let list = queue.iter().map(track_json).collect::<Value>();
            if write(&self.folder, QUEUE, &list.to_string()).is_ok() {
                self.queue = hash;
            }
        }
        let text = place_json(&place).to_string();
        if place != self.place && write(&self.folder, PLACE, &text).is_ok() {
            self.place = place;
        }
    }
}

/// Yarıda elektrik giderse eskisi dursun diye önce yanına yazıp sonra adını değiştiriyoruz.
pub fn write(folder: &Path, name: &str, text: &str) -> std::io::Result<()> {
    fs::create_dir_all(folder)?;
    let new = folder.join(format!("{name}.yeni"));
    fs::write(&new, text)?;
    fs::rename(new, folder.join(name))
}

fn hash(queue: &[Track]) -> u64 {
    let mut hasher = DefaultHasher::new();
    // Süre gibi eksikler sonradan tamamlanıyor; onlar da kaydedilsin.
    for track in queue {
        (&track.id, track.seconds, &track.album, &track.artist_id).hash(&mut hasher);
    }
    hasher.finish()
}

fn place(value: &Value) -> Place {
    let number = |value: &Value| value.as_f64().filter(|n| n.is_finite());
    let positive = |name: &str| number(&value[name]).unwrap_or(0.0).max(0.0);
    let window = &value["pencere"];
    let size = number(&window["en"]).zip(number(&window["boy"]));
    let at = |name: &str| window[name].as_i64().and_then(|n| i32::try_from(n).ok());
    Place {
        current: value["calan"].as_u64().unwrap_or(0) as usize,
        id: value["kimlik"].as_str().unwrap_or_default().to_owned(),
        second: positive("saniye"),
        listened: positive("dinlenen"),
        window: size.map(|(width, height)| Window {
            size: [width, height],
            position: at("x").zip(at("y")).map(|(x, y)| [x, y]),
            maximized: window["tam_ekran"].as_bool().unwrap_or(false),
        }),
    }
}

fn place_json(place: &Place) -> Value {
    json!({
        "calan": place.current,
        "kimlik": place.id,
        "saniye": place.second,
        "dinlenen": place.listened,
        "pencere": place.window.map(|window| json!({
            "en": window.size[0],
            "boy": window.size[1],
            "x": window.position.map(|[x, _]| x),
            "y": window.position.map(|[_, y]| y),
            "tam_ekran": window.maximized,
        })),
    })
}

pub fn track_json(track: &Track) -> Value {
    let mut value = json!({
        "id": track.id,
        "ad": track.title,
        "sanatci": track.artist,
        "sanatci_id": track.artist_id,
        "album": track.album,
        "album_id": track.album_id,
        "sure": track.seconds,
        "kapak": track.thumb,
    });
    if !track.artists.is_empty() {
        let names = track.artists.iter().map(|name| json!([name.text, name.id]));
        value["sanatcilar"] = names.collect();
    }
    value
}

/// Beğeni ve kitaplık bilgisi bayatlayabileceği için saklanmıyor; şarkı çalınca geliyor.
pub fn track(value: &Value) -> Option<Track> {
    let text = |name: &str| value[name].as_str().map(str::to_owned);
    let name = |value: &Value| {
        Some(Name { text: value[0].as_str()?.to_owned(), id: value[1].as_str()?.to_owned() })
    };
    Some(Track {
        id: text("id").filter(|id| !id.is_empty())?,
        title: text("ad")?,
        artist: text("sanatci").unwrap_or_default(),
        artist_id: text("sanatci_id"),
        artists: value["sanatcilar"].as_array().into_iter().flatten().filter_map(name).collect(),
        album: text("album"),
        album_id: text("album_id"),
        seconds: value["sure"].as_u64().map(|seconds| seconds as u32),
        thumb: text("kapak"),
        ..Track::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("tini-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        folder
    }

    fn song(i: usize) -> Track {
        Track { id: format!("s{i}"), title: format!("Şarkı {i}"), seconds: Some(200), ..Track::default() }
    }

    #[test]
    fn remembers_everything() {
        let folder = folder("hatirla");
        let (mut memory, queue, place) = Memory::open(folder.clone());
        assert_eq!((queue.len(), place), (0, Place::default()));

        let mut queue = (0..5).map(song).collect::<Vec<_>>();
        queue[2] = Track {
            artist: "Tarkan ve Volta".into(),
            artist_id: Some("UC1".into()),
            artists: vec![
                Name { text: "Tarkan".into(), id: "UC1".into() },
                Name { text: "Volta".into(), id: "UC2".into() },
            ],
            album: Some("Karma".into()),
            album_id: Some("MPRE1".into()),
            thumb: Some("https://x/y".into()),
            ..song(2)
        };
        let window = Window { size: [1300.0, 800.5], position: Some([-20, 40]), maximized: true };
        let place =
            Place { current: 2, id: "s2".into(), second: 61.5, listened: 40.0, window: Some(window) };
        memory.save(&queue, place.clone());
        let (_, old_queue, old_place) = Memory::open(folder.clone());
        assert_eq!((old_queue, old_place), (queue, place));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn long_queues_are_cut_around_the_current_song() {
        let folder = folder("uzun");
        let (mut memory, ..) = Memory::open(folder.clone());
        let queue = (0..5000).map(song).collect::<Vec<_>>();
        memory.save(&queue, Place { current: 3000, id: "s3000".into(), ..Place::default() });
        let (_, queue, place) = Memory::open(folder.clone());
        assert_eq!((queue.len(), queue[place.current].id.as_str()), (1000, "s3000"));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn broken_files_do_not_hurt() {
        let folder = folder("bozuk");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(QUEUE), r#"[{"id":"a","ad":"A"},{"id":5},{"id":"b","ad":"B"}]"#).unwrap();
        fs::write(folder.join(PLACE), r#"{"calan":7,"kimlik":"b","saniye":-4,"pencere":{"en":"x"}}"#).unwrap();
        let (_, queue, place) = Memory::open(folder.clone());
        assert_eq!(queue.len(), 2);
        assert_eq!((place.current, place.second, place.window), (1, 0.0, None));
        // Sıra dosyası başka bir zamandan kalmış; çalan şarkı içinde yok.
        fs::write(folder.join(PLACE), r#"{"calan":1,"kimlik":"z","saniye":90}"#).unwrap();
        let (_, _, place) = Memory::open(folder.clone());
        assert_eq!((place.current, place.second), (0, 0.0));
        fs::write(folder.join(QUEUE), "{{{").unwrap();
        assert!(Memory::open(folder.clone()).1.is_empty());
        fs::remove_dir_all(folder).unwrap();
    }
}
