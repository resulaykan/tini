//! Albüm kapaklarını arka planda indirir ve tam ekranda duracağı boyda saklar.
//!
//! Küçültme, köşe yuvarlama ve renk seçme burada, bir kez yapılıyor. Çizim sırasında
//! geriye düz bir piksel kopyası kalıyor; hem hızlı, hem keskin, hem az bellek.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};
use image::imageops::FilterType;
use image::{DynamicImage, RgbaImage};

use crate::stash;

const WORKERS: usize = 6;
/// Toplam boyut bunu geçince en uzun süredir görünmeyenler atılır. Diskte de duruyorlar;
/// burası yalnızca az önceki sayfalara beklemeden dönmek için.
const LIMIT: usize = 10 * 1024 * 1024;
/// Bundan çabuk gelen kapak belirerek değil, doğrudan görünür.
const QUICK: Duration = Duration::from_millis(120);
/// İndirilemeyen kapak bu kadar sonra yeniden denenir.
const RETRY: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    /// Tam istenen boyun adresi.
    url: String,
    /// Kenarının piksel uzunluğu.
    pixels: u32,
    /// Sanatçı resimleri tam daire.
    circle: bool,
}

#[derive(Clone)]
pub struct Picture {
    pub image: ColorImage,
    pub tint: Color32,
}

pub struct Cover {
    pub texture: TextureHandle,
    /// Kapağın baskın rengi.
    pub tint: Color32,
    /// Göz fark etmeden geldi; belirme animasyonu gerekmez.
    pub quick: bool,
}

enum State {
    Asked(Instant),
    Failed(Instant),
    Ready(Cover),
}

struct Slot {
    state: State,
    last_used: u64,
}

impl Slot {
    fn cover(&self) -> Option<&Cover> {
        match &self.state {
            State::Ready(cover) => Some(cover),
            _ => None,
        }
    }
}

/// İndirilmeyi bekleyenler. Kanal değil, çünkü sayfa değişince eskisinin kapakları sıradan
/// çıkmalı; yenisininkiler onları beklemesin.
#[derive(Default)]
struct Queue {
    waiting: Mutex<Waiting>,
    bell: Condvar,
}

#[derive(Default)]
struct Waiting {
    keys: VecDeque<Key>,
    closed: bool,
}

impl Queue {
    fn next(&self) -> Option<Key> {
        let mut waiting = self.waiting.lock().unwrap();
        loop {
            if waiting.closed {
                return None;
            }
            if let Some(key) = waiting.keys.pop_front() {
                return Some(key);
            }
            waiting = self.bell.wait(waiting).unwrap();
        }
    }

    fn push(&self, key: Key) {
        self.waiting.lock().unwrap().keys.push_back(key);
        self.bell.notify_one();
    }
}

pub struct Covers {
    slots: HashMap<Key, Slot>,
    bytes: usize,
    frame: u64,
    queue: Arc<Queue>,
}

impl Drop for Covers {
    fn drop(&mut self) {
        self.queue.waiting.lock().unwrap().closed = true;
        self.queue.bell.notify_all();
    }
}

impl Covers {
    /// `on_ready` indirilemeyenler için de çağrılır.
    pub fn new(
        agent: ureq::Agent,
        on_ready: impl Fn(Key, Option<Picture>) + Clone + Send + 'static,
    ) -> Self {
        let queue = Arc::new(Queue::default());
        for _ in 0..WORKERS {
            let (queue, agent, on_ready) = (queue.clone(), agent.clone(), on_ready.clone());
            thread::spawn(move || {
                while let Some(key) = queue.next() {
                    let picture = load(&agent, &key);
                    on_ready(key, picture);
                }
            });
        }
        Self { slots: HashMap::new(), bytes: 0, frame: 0, queue }
    }

    /// Kapak hazırsa döner, değilse istenir ve o gelene kadar varsa başka boydaki hâli döner.
    pub fn get(&mut self, url: &str, pixels: u32, circle: bool) -> Option<&Cover> {
        let key = Key { url: sized(url, pixels), pixels, circle };
        let (frame, queue) = (self.frame, &self.queue);
        let ask = || {
            queue.push(key.clone());
            State::Asked(Instant::now())
        };
        let slot = match self.slots.get_mut(&key) {
            Some(slot) => {
                if matches!(slot.state, State::Failed(at) if at.elapsed() > RETRY) {
                    slot.state = ask();
                }
                slot
            }
            None => {
                let state = ask();
                self.slots.entry(key.clone()).or_insert(Slot { state, last_used: 0 })
            }
        };
        slot.last_used = frame;
        let key = if slot.cover().is_some() { key } else { self.stand_in(&key)? };
        let slot = self.slots.get_mut(&key)?;
        slot.last_used = frame;
        slot.cover()
    }

    /// Aynı resmin elimizdeki en büyük hâli.
    fn stand_in(&self, wanted: &Key) -> Option<Key> {
        let same = |key: &Key| key.circle == wanted.circle && base(&key.url) == base(&wanted.url);
        let ready = self.slots.iter().filter(|(key, slot)| slot.cover().is_some() && same(key));
        ready.map(|(key, _)| key).max_by_key(|key| key.pixels).cloned()
    }

    pub fn insert(&mut self, ctx: &Context, key: Key, picture: Option<Picture>) {
        // İndirilirken ekrandan çıkıp atılmış olabilir; o zaman belleğe hiç alma.
        let Some(slot) = self.slots.get_mut(&key) else { return };
        let State::Asked(since) = slot.state else { return };
        let Some(picture) = picture else {
            slot.state = State::Failed(Instant::now());
            return;
        };
        self.bytes += bytes(key.pixels);
        let texture = ctx.load_texture(key.url, picture.image, TextureOptions::LINEAR);
        let quick = since.elapsed() < QUICK;
        slot.state = State::Ready(Cover { texture, tint: picture.tint, quick });
    }

    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Son çizilen karede henüz gelmemiş kapaklar: adresi ve diskte olup olmadığı.
    #[cfg(test)]
    pub fn missing(&self) -> Vec<(&str, bool)> {
        let seen = self.slots.iter().filter(|(_, slot)| slot.last_used + 1 == self.frame);
        let seen = seen.filter(|(_, slot)| slot.cover().is_none());
        seen.map(|(key, _)| (key.url.as_str(), stash::read(&key.url).is_some())).collect()
    }

    /// Her karenin sonunda çağrılır.
    pub fn end_frame(&mut self) {
        let frame = self.frame;
        self.frame += 1;
        // Gelmeden ekrandan çıkanlardan vazgeç; dönülürse yeniden istenir.
        let before = self.slots.len();
        self.slots.retain(|_, slot| slot.last_used == frame || slot.cover().is_some());
        if self.slots.len() < before {
            let slots = &self.slots;
            self.queue.waiting.lock().unwrap().keys.retain(|key| slots.contains_key(key));
        }
        if self.bytes > LIMIT {
            self.make_room(frame);
        }
    }

    /// Ekranda olmayanları, en eski görünenden başlayarak sınırın dörtte üçüne kadar atar.
    fn make_room(&mut self, frame: u64) {
        let hidden = self.slots.iter().filter(|(_, slot)| slot.last_used != frame);
        let mut hidden = hidden.map(|(key, slot)| (slot.last_used, key.clone())).collect::<Vec<_>>();
        hidden.sort_by_key(|(last_used, _)| *last_used);
        for (_, key) in hidden {
            if self.bytes <= LIMIT / 4 * 3 {
                return;
            }
            self.bytes -= bytes(key.pixels);
            self.slots.remove(&key);
        }
    }
}

fn bytes(pixels: u32) -> usize {
    (pixels * pixels * 4) as usize
}

/// Kapağın köşe yarıçapı, kenarına göre.
pub fn radius(side: f32) -> f32 {
    3.0 + side * 0.015
}

/// Kapağı bu thread'de indirir; belleğe alınmaz, sayfaların kapaklarına karışmaz.
#[cfg(windows)]
pub fn fetch(agent: &ureq::Agent, url: &str, pixels: u32) -> Option<Picture> {
    load(agent, &Key { url: sized(url, pixels), pixels, circle: false })
}

/// Diskteyse oradan, değilse internetten.
fn load(agent: &ureq::Agent, key: &Key) -> Option<Picture> {
    if let Some(bytes) = stash::read(&key.url) {
        match prepare(&bytes, key) {
            Some(picture) => return Some(picture),
            None => stash::remove(&key.url),
        }
    }
    let bytes = agent.get(&key.url).call().ok()?.body_mut().read_to_vec().ok()?;
    let picture = prepare(&bytes, key)?;
    stash::write(&key.url, &bytes);
    Some(picture)
}

fn prepare(bytes: &[u8], Key { url, pixels, circle }: &Key) -> Option<Picture> {
    let image = square(image::load_from_memory(bytes).ok()?, url.contains("ytimg.com/"));
    let mut image = image.resize_exact(*pixels, *pixels, FilterType::Triangle).into_rgba8();
    let tint = dominant_color(&image);
    let side = *pixels as f32;
    round_corners(&mut image, if *circle { side / 2.0 } else { radius(side) });
    let image = ColorImage::from_rgba_unmultiplied([*pixels as usize; 2], &image);
    Some(Picture { image, tint })
}

fn resizable(url: &str) -> bool {
    url.contains("googleusercontent.com/") || url.contains("ggpht.com/")
}

/// Adresin boydan bağımsız bölümü; aynı resmin bütün boylarında aynı.
fn base(url: &str) -> &str {
    if resizable(url) {
        return url.rsplit_once('=').map_or(url, |(base, _)| base);
    }
    let video = url.split_once("ytimg.com/vi/").and_then(|(_, rest)| rest.split_once('/'));
    video.map_or(url, |(id, _)| id)
}

/// Google'ın resim sunucusu istenen boyu adresin sonundan okuyor: `…=w120-h120-p-l90-rj`.
/// `p`, geniş resimleri (sanatçı fotoğrafları) ortasından kare kestiriyor.
pub fn sized(url: &str, pixels: u32) -> String {
    match url.rsplit_once('=') {
        Some((base, _)) if resizable(url) => format!("{base}=w{pixels}-h{pixels}-p-l90-rj"),
        _ => match url.split_once("ytimg.com/vi/").and_then(|(_, rest)| rest.split_once('/')) {
            Some((id, _)) if pixels > 120 => format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg"),
            _ => url.to_owned(),
        },
    }
}

/// Ortadan kare keser. Video kapaklarının 4:3 olanlarında üstte ve altta siyah bant var.
fn square(image: DynamicImage, video: bool) -> DynamicImage {
    let (width, height) = (image.width(), image.height());
    let bands = video && width * 3 == height * 4;
    let side = if bands { height * 3 / 4 } else { width.min(height) };
    image.crop_imm((width - side) / 2, (height - side) / 2, side, side)
}

/// Canlı renklere ağırlık veren ortalama; düz ortalama hep çamur rengi çıkıyor.
fn dominant_color(image: &RgbaImage) -> Color32 {
    let mut sum = [0.0f32; 3];
    let mut total = 0.0;
    for pixel in image.pixels() {
        let [r, g, b, a] = pixel.0;
        let vivid = f32::from(r.max(g).max(b) - r.min(g).min(b)) / 255.0;
        let weight = (0.02 + vivid * vivid) * f32::from(a) / 255.0;
        total += weight;
        for (sum, channel) in sum.iter_mut().zip([r, g, b]) {
            *sum += f32::from(channel) * weight;
        }
    }
    let [r, g, b] = sum.map(|s| (s / total.max(f32::EPSILON)) as u8);
    Color32::from_rgb(r, g, b)
}

fn round_corners(image: &mut RgbaImage, radius: f32) {
    let side = image.width() as f32;
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        // En yakın köşenin içindeki daire merkezine uzaklık; kenarlarda sıfır kalır.
        let into_corner = |at: u32| {
            let at = at as f32 + 0.5;
            (radius - at.min(side - at)).max(0.0)
        };
        let coverage = radius + 0.5 - into_corner(x).hypot(into_corner(y));
        pixel.0[3] = (f32::from(pixel.0[3]) * coverage.clamp(0.0, 1.0)) as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn asks_for_the_exact_size() {
        let url = "https://lh3.googleusercontent.com/abc=w60-h60-l90-rj";
        assert_eq!(sized(url, 264), "https://lh3.googleusercontent.com/abc=w264-h264-p-l90-rj");
        let video = "https://i.ytimg.com/vi/XYZ/sddefault.jpg?sqp=-oay==&rs=AB";
        assert_eq!(sized(video, 44), video);
        assert_eq!(sized(video, 264), "https://i.ytimg.com/vi/XYZ/hqdefault.jpg");
        let other = "https://www.gstatic.com/begenilenler.png";
        assert_eq!(sized(other, 264), other);
    }

    #[test]
    fn sizes_of_one_picture_are_related() {
        let small = "https://lh3.googleusercontent.com/abc=w60-h60-l90-rj";
        assert_eq!(base(small), base(&sized(small, 264)));
        let video = "https://i.ytimg.com/vi/XYZ/sddefault.jpg?sqp=-oay==&rs=AB";
        assert_eq!(base(video), base(&sized(video, 264)));
        assert_ne!(base(small), base("https://lh3.googleusercontent.com/abd=w60-h60"));
    }

    /// İnternete çıkmayan bir depo: istekler kapalı kapıya gider, resimleri biz koyarız.
    fn covers() -> Covers {
        let mut covers = Covers::new(crate::http_agent(), |_, _| {});
        covers.queue.waiting.lock().unwrap().closed = true;
        covers.queue.bell.notify_all();
        covers.frame = 1;
        covers
    }

    fn put(covers: &mut Covers, ctx: &Context, url: &str, pixels: u32) {
        covers.get(url, pixels, false);
        let image = ColorImage::filled([pixels as usize; 2], Color32::RED);
        let key = Key { url: sized(url, pixels), pixels, circle: false };
        covers.insert(ctx, key, Some(Picture { image, tint: Color32::RED }));
    }

    #[test]
    fn a_smaller_copy_stands_in() {
        let (ctx, mut covers) = (Context::default(), covers());
        let url = "https://lh3.googleusercontent.com/abc=w60-h60";
        put(&mut covers, &ctx, url, 40);
        let size = |cover: Option<&Cover>| cover.map(|cover| cover.texture.resolution()[0]);
        assert_eq!(size(covers.get(url, 200, false)), Some(40), "büyüğü gelene kadar küçüğü");
        assert_eq!(size(covers.get(url, 200, true)), None, "daire başka");
        put(&mut covers, &ctx, url, 200);
        assert_eq!(size(covers.get(url, 200, false)), Some(200));
        assert_eq!(size(covers.get(url, 40, false)), Some(40));
    }

    #[test]
    fn recent_covers_stay() {
        let (ctx, mut covers) = (Context::default(), covers());
        let url = |i: usize| format!("https://lh3.googleusercontent.com/{i}=w60");
        // Her biri 1 MB; 12 sayfada birer kapak, ilkine her sayfada yeniden bakılıyor.
        for i in 0..12 {
            put(&mut covers, &ctx, &url(i), 512);
            covers.get(&url(0), 512, false);
            covers.end_frame();
        }
        assert!(covers.bytes <= LIMIT, "{}", covers.bytes);
        let left = (0..12).map(|i| {
            let key = Key { url: sized(&url(i), 512), pixels: 512, circle: false };
            covers.slots.contains_key(&key)
        });
        let left = left.collect::<Vec<_>>();
        assert!(left[0] && left[8..].iter().all(|here| *here), "{left:?}");
        assert!(!left[1] && !left[2], "{left:?}");
        assert_eq!(covers.bytes, covers.slots.len() * bytes(512));
    }

    #[test]
    fn unseen_requests_are_dropped() {
        let mut covers = covers();
        covers.get("https://x/1", 40, false);
        covers.end_frame();
        covers.get("https://x/2", 40, false);
        assert_eq!(covers.queue.waiting.lock().unwrap().keys.len(), 2);
        covers.end_frame();
        let waiting = covers.queue.waiting.lock().unwrap();
        assert_eq!(waiting.keys.iter().map(|key| key.url.as_str()).collect::<Vec<_>>(), ["https://x/2"]);
        assert_eq!(covers.slots.len(), 1);
    }

    #[test]
    fn corners_become_transparent() {
        let mut image = RgbaImage::from_pixel(40, 40, Rgba([200, 0, 0, 255]));
        round_corners(&mut image, 8.0);
        assert_eq!(image.get_pixel(0, 0).0[3], 0);
        assert_eq!(image.get_pixel(39, 39).0[3], 0);
        assert_eq!(image.get_pixel(20, 0).0[3], 255);
        assert_eq!(image.get_pixel(20, 20).0[3], 255);
    }

    #[test]
    fn vivid_colors_win() {
        let mut image = RgbaImage::from_pixel(10, 10, Rgba([90, 90, 90, 255]));
        (0..10).for_each(|x| image.put_pixel(x, 0, Rgba([250, 20, 20, 255])));
        let [r, g, ..] = dominant_color(&image).to_array();
        assert!(r > 200 && g < 60, "{r} {g}");
    }

    #[test]
    fn black_bands_are_cropped() {
        let image = DynamicImage::new_rgb8(480, 360);
        assert_eq!(square(image.clone(), true).width(), 270);
        assert_eq!(square(image, false).width(), 360);
    }
}
