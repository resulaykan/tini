//! Albüm kapaklarını arka planda indirir ve tam ekranda duracağı boyda saklar.
//!
//! Küçültme, köşe yuvarlama ve renk seçme burada, bir kez yapılıyor. Çizim sırasında
//! geriye düz bir piksel kopyası kalıyor; hem hızlı, hem keskin, hem az bellek.

use std::collections::HashMap;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};
use image::imageops::FilterType;
use image::{DynamicImage, RgbaImage};

const WORKERS: usize = 3;
/// Toplam boyut bunu geçince ekranda olmayanlar atılır.
const LIMIT: usize = 4 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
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
}

struct Slot {
    /// `None`: istendi ama henüz gelmedi (ya da indirilemedi).
    cover: Option<Cover>,
    last_used: u64,
}

pub struct Covers {
    slots: HashMap<Key, Slot>,
    bytes: usize,
    frame: u64,
    jobs: Sender<Key>,
}

impl Covers {
    pub fn new(
        agent: ureq::Agent,
        on_ready: impl Fn(Key, Picture) + Clone + Send + 'static,
    ) -> Self {
        let (jobs, queue) = mpsc::channel::<Key>();
        let queue = Arc::new(Mutex::new(queue));
        for _ in 0..WORKERS {
            let (queue, agent, on_ready) = (queue.clone(), agent.clone(), on_ready.clone());
            thread::spawn(move || {
                loop {
                    // Kilit yalnızca bu satır boyunca tutulur, indirme sırasında değil.
                    let Ok(key) = queue.lock().unwrap().recv() else { return };
                    if let Some(picture) = download(&agent, &key) {
                        on_ready(key, picture);
                    }
                }
            });
        }
        Self { slots: HashMap::new(), bytes: 0, frame: 0, jobs }
    }

    /// Kapak hazırsa döner, değilse indirmeyi başlatır.
    pub fn get(&mut self, url: &str, pixels: u32, circle: bool) -> Option<&Cover> {
        let key = Key { url: url.to_owned(), pixels, circle };
        let slot = self.slots.entry(key).or_insert_with_key(|key| {
            let _ = self.jobs.send(key.clone());
            Slot { cover: None, last_used: 0 }
        });
        slot.last_used = self.frame;
        slot.cover.as_ref()
    }

    pub fn insert(&mut self, ctx: &Context, key: Key, picture: Picture) {
        // İndirilirken ekrandan çıkıp atılmış olabilir; o zaman belleğe hiç alma.
        if let Some(slot) = self.slots.get_mut(&key) {
            self.bytes += bytes(key.pixels);
            let texture = ctx.load_texture(key.url, picture.image, TextureOptions::LINEAR);
            slot.cover = Some(Cover { texture, tint: picture.tint });
        }
    }

    /// Her karenin sonunda çağrılır.
    pub fn end_frame(&mut self) {
        if self.bytes > LIMIT {
            self.slots.retain(|_, slot| slot.last_used == self.frame);
            let loaded = self.slots.iter().filter(|(_, slot)| slot.cover.is_some());
            self.bytes = loaded.map(|(key, _)| bytes(key.pixels)).sum();
        }
        self.frame += 1;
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
pub fn fetch(agent: &ureq::Agent, url: String, pixels: u32) -> Option<Picture> {
    download(agent, &Key { url, pixels, circle: false })
}

fn download(agent: &ureq::Agent, Key { url, pixels, circle }: &Key) -> Option<Picture> {
    let bytes = agent.get(sized(url, *pixels)).call().ok()?.body_mut().read_to_vec().ok()?;
    let image = square(image::load_from_memory(&bytes).ok()?, url.contains("ytimg.com/"));
    let mut image = image.resize_exact(*pixels, *pixels, FilterType::Triangle).into_rgba8();
    let tint = dominant_color(&image);
    let side = *pixels as f32;
    round_corners(&mut image, if *circle { side / 2.0 } else { radius(side) });
    let image = ColorImage::from_rgba_unmultiplied([*pixels as usize; 2], &image);
    Some(Picture { image, tint })
}

/// Google'ın resim sunucusu istenen boyu adresin sonundan okuyor: `…=w120-h120-p-l90-rj`.
/// `p`, geniş resimleri (sanatçı fotoğrafları) ortasından kare kestiriyor.
pub fn sized(url: &str, pixels: u32) -> String {
    let resizable = url.contains("googleusercontent.com/") || url.contains("ggpht.com/");
    match url.rsplit_once('=') {
        Some((base, _)) if resizable => format!("{base}=w{pixels}-h{pixels}-p-l90-rj"),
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
