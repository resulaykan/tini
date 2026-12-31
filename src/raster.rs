//! Yazılım çizicisi: egui'nin ürettiği üçgenleri ekran kartı kullanmadan piksele döker.
//!
//! Neden? OpenGL kullanmak için ekran kartı sürücüsünü sürecimize yüklemek gerekiyor ve
//! tek başına uygulamanın geri kalanından fazla bellek yiyor. Bizim ekranımız çoğunlukla
//! durağan yazı ve kutulardan oluştuğu için işlemci bunu rahatça yetiştiriyor.
//!
//! Hız iki yerden geliyor: yazı ve resimler üçgen değil dikdörtgen olarak kopyalanır,
//! ayrıca iki kare arasında yalnızca değişen bölge yeniden çizilir.

use std::collections::HashMap;
use std::sync::Arc;

use egui::epaint::textures::TexturesDelta;
use egui::epaint::{ClippedShape, ImageData, Mesh, Primitive, Vertex};
use egui::{ClippedPrimitive, Color32, ColorImage, Pos2, TextureFilter, TextureId};

/// Ekran pikselleri, `0x00RRGGBB`.
pub struct Canvas<'a> {
    pub pixels: &'a mut [u32],
    pub width: usize,
    /// İlk satırın penceredeki yeri; pencerenin yalnızca bir şeridi çiziliyorsa sıfır değil.
    pub top: i32,
}

/// Piksel dikdörtgeni; sağ ve alt kenar dahil değil.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Area {
    pub fn is_empty(&self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }

    pub fn intersect(self, other: Self) -> Self {
        Self {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        }
    }

    #[cfg(target_os = "macos")]
    pub fn size(&self) -> i32 {
        (self.x1 - self.x0) * (self.y1 - self.y0)
    }

    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }
}

struct Texture {
    width: usize,
    height: usize,
    /// egui'nin elindekiyle ortak; aynı resmi iki kez saklamıyoruz.
    image: Arc<ColorImage>,
    smooth: bool,
}

#[derive(Default)]
pub struct Renderer {
    textures: HashMap<TextureId, Texture>,
    /// Ekranda şu an duran şekiller; yeni kareyle karşılaştırmak için.
    shapes: Vec<ClippedShape>,
    /// Bunların çizildiği boyut ve ölçek. `None`: ekranda ne olduğunu bilmiyoruz.
    drawn_at: Option<(usize, usize, f32)>,
}

impl Renderer {
    pub fn update_textures(&mut self, delta: &TexturesDelta) {
        for (id, patches) in &delta.set {
            for patch in patches {
                let ImageData::Color(image) = &patch.image;
                let [width, height] = image.resolution();
                match (patch.pos, self.textures.get_mut(id)) {
                    (Some([left, top]), Some(texture)) => {
                        let stride = texture.width;
                        let pixels = Arc::make_mut(&mut texture.image).pixels_mut();
                        for (row, source) in image.pixels().chunks_exact(width).enumerate() {
                            let start = (top + row) * stride + left;
                            pixels[start..start + width].copy_from_slice(source);
                        }
                    }
                    _ => {
                        let smooth = patch.options.magnification == TextureFilter::Linear;
                        let texture = Texture { width, height, image: image.clone(), smooth };
                        if self.textures.insert(*id, texture).is_some() {
                            self.forget(); // harfler atlasta yer değiştirmiş olabilir
                        }
                    }
                }
            }
        }
    }

    /// Elimizdeki bütün resimler; ekran kartına geçerken ona da yüklemek için.
    pub fn images(&self) -> impl Iterator<Item = (TextureId, &ColorImage, bool)> {
        self.textures.iter().map(|(id, texture)| (*id, &*texture.image, texture.smooth))
    }

    pub fn free_textures(&mut self, delta: &TexturesDelta) {
        for id in &delta.free {
            self.textures.remove(id);
        }
    }

    /// Yeni kareyi saklar, eskisine göre yeniden çizilmesi gereken bölgeleri döner.
    pub fn damage(
        &mut self,
        size: (usize, usize),
        scale: f32,
        shapes: Vec<ClippedShape>,
    ) -> Vec<Area> {
        let screen = Area { x0: 0, y0: 0, x1: size.0 as i32, y1: size.1 as i32 };
        let drawn_at = self.drawn_at.replace((size.0, size.1, scale));
        let old = std::mem::replace(&mut self.shapes, shapes);
        if drawn_at != self.drawn_at {
            return vec![screen];
        }

        let mut areas = Vec::new();
        let mut add = |shape| add_area(&mut areas, bounds(shape, scale).intersect(screen));
        if old.len() == self.shapes.len() {
            for (old, new) in old.iter().zip(&self.shapes).filter(|(old, new)| old != new) {
                add(old);
                add(new);
            }
        } else {
            // Şekil eklenmiş ya da çıkmış: baştan ve sondan aynı kalanları ayıkla.
            let same = |(a, b): &(&ClippedShape, &ClippedShape)| a == b;
            let start = old.iter().zip(&self.shapes).take_while(same).count();
            let (old, new) = (&old[start..], &self.shapes[start..]);
            let end = old.iter().rev().zip(new.iter().rev()).take_while(same).count();
            old[..old.len() - end].iter().for_each(&mut add);
            new[..new.len() - end].iter().for_each(&mut add);
        }
        areas
    }

    /// Bir sonraki karede her şey yeniden çizilsin.
    pub fn forget(&mut self) {
        self.drawn_at = None;
    }

    /// Verilen bölgelere değen şekiller. Gerisini üçgene çevirmeye bile gerek yok.
    pub fn shapes_in(&self, areas: &[Area]) -> Vec<ClippedShape> {
        let Some((.., scale)) = self.drawn_at else { return Vec::new() };
        let touches = |shape: &&ClippedShape| {
            let bounds = bounds(shape, scale);
            areas.iter().any(|area| !area.intersect(bounds).is_empty())
        };
        self.shapes.iter().filter(touches).cloned().collect()
    }

    /// `area` içini baştan çizer, dışına dokunmaz.
    pub fn paint(
        &self,
        canvas: &mut Canvas<'_>,
        area: Area,
        background: Color32,
        pixels_per_point: f32,
        primitives: &[ClippedPrimitive],
    ) {
        let background = pack(background.to_array());
        for y in area.y0..area.y1 {
            canvas.row(y, area.x0, area.x1).fill(background);
        }
        for ClippedPrimitive { clip_rect, primitive } in primitives {
            let clip = to_pixels(*clip_rect, pixels_per_point).intersect(area);
            if let Primitive::Mesh(mesh) = primitive
                && !clip.is_empty()
                && let Some(texture) = self.textures.get(&mesh.texture_id)
            {
                paint_mesh(canvas, clip, mesh, texture, pixels_per_point);
            }
        }
    }
}

/// Şeklin kaplayabileceği pikseller.
fn bounds(shape: &ClippedShape, scale: f32) -> Area {
    // İpucu kutusu gibi büyüyerek açılan şeyler, üçgene çevrildikten sonra ölçekleniyor.
    let rect = shape.transform_after_tessellation * shape.shape.visual_bounding_rect();
    to_pixels(rect.expand(1.5), scale).intersect(to_pixels(shape.clip_rect, scale))
}

/// Bölgeyi listeye ekler; çakışanlar birleşir ki hiçbir piksel iki kez çizilmesin.
fn add_area(areas: &mut Vec<Area>, mut area: Area) {
    if area.is_empty() {
        return;
    }
    while let Some(at) = areas.iter().position(|other| !other.intersect(area).is_empty()) {
        area = area.union(areas.swap_remove(at));
    }
    areas.push(area);
}

impl Canvas<'_> {
    fn row(&mut self, y: i32, x0: i32, x1: i32) -> &mut [u32] {
        let start = (y - self.top) as usize * self.width;
        &mut self.pixels[start + x0 as usize..start + x1 as usize]
    }

    /// Alfayı doldurur. Biz kullanmıyoruz ama macOS sıfırı saydam sayıyor.
    #[cfg(target_os = "macos")]
    pub fn make_opaque(&mut self, area: Area) {
        for y in area.y0..area.y1 {
            self.row(y, area.x0, area.x1).iter_mut().for_each(|pixel| *pixel |= 0xff00_0000);
        }
    }
}

fn to_pixels(rect: egui::Rect, scale: f32) -> Area {
    Area {
        x0: (rect.min.x * scale).round() as i32,
        y0: (rect.min.y * scale).round() as i32,
        x1: (rect.max.x * scale).round() as i32,
        y1: (rect.max.y * scale).round() as i32,
    }
}

fn paint_mesh(canvas: &mut Canvas<'_>, clip: Area, mesh: &Mesh, texture: &Texture, scale: f32) {
    let vertex = |index: u32| &mesh.vertices[index as usize];
    let mut rest = mesh.indices.as_slice();
    while rest.len() >= 3 {
        if let Some(six) = rest.first_chunk::<6>()
            && let Some(quad) = Quad::detect(six.map(vertex))
        {
            quad.paint(canvas, clip, texture, scale);
            rest = &rest[6..];
        } else {
            paint_triangle(canvas, clip, [rest[0], rest[1], rest[2]].map(vertex), texture, scale);
            rest = &rest[3..];
        }
    }
}

/// Kenarları eksenlere paralel, tek renkli dikdörtgen: harfler, resimler, düz kutular.
struct Quad {
    min: Pos2,
    max: Pos2,
    uv_min: Pos2,
    uv_max: Pos2,
    color: Color32,
}

impl Quad {
    /// Art arda iki üçgen birlikte bir dikdörtgen mi?
    fn detect(v: [&Vertex; 6]) -> Option<Self> {
        let color = v[0].color;
        if v.iter().any(|v| v.color != color) {
            return None;
        }
        let min = v[0].pos.min(v[1].pos).min(v[2].pos);
        let max = v[0].pos.max(v[1].pos).max(v[2].pos);
        let mut uv = [[None; 2]; 2];
        let mut corners = [0u8; 2];
        for (i, v) in v.iter().enumerate() {
            let right = v.pos.x == max.x;
            let bottom = v.pos.y == max.y;
            if !(right || v.pos.x == min.x) || !(bottom || v.pos.y == min.y) {
                return None;
            }
            corners[i / 3] |= 1 << (usize::from(right) | usize::from(bottom) << 1);
            // Doku koordinatı da köşelerle uyumlu olmalı (döndürülmüş resim olmasın).
            if *uv[0][usize::from(right)].get_or_insert(v.uv.x) != v.uv.x
                || *uv[1][usize::from(bottom)].get_or_insert(v.uv.y) != v.uv.y
            {
                return None;
            }
        }
        // Her üçgen üç farklı köşe tutmalı, eksik köşeleri de karşılıklı olmalı.
        let missing = corners.map(|c| (!c & 0xf).trailing_zeros());
        if corners.iter().any(|c| c.count_ones() != 3) || missing[0] + missing[1] != 3 {
            return None;
        }
        Some(Self {
            min,
            max,
            uv_min: Pos2::new(uv[0][0]?, uv[1][0]?),
            uv_max: Pos2::new(uv[0][1]?, uv[1][1]?),
            color,
        })
    }

    fn paint(&self, canvas: &mut Canvas<'_>, clip: Area, texture: &Texture, scale: f32) {
        let (min, max) = (self.min * scale, self.max * scale);
        let area = Area {
            x0: first_pixel(min.x),
            y0: first_pixel(min.y),
            x1: first_pixel(max.x),
            y1: first_pixel(max.y),
        }
        .intersect(clip);
        if area.is_empty() {
            return;
        }
        if self.uv_min == self.uv_max {
            let color = multiply(texture.nearest(self.uv_min), self.color);
            for y in area.y0..area.y1 {
                fill(canvas.row(y, area.x0, area.x1), color);
            }
            return;
        }

        // Piksel başına düşen doku adımı; harflerde ve hazır boyuttaki kapaklarda tam 1.
        let size = [texture.width as f32, texture.height as f32];
        let step_x = (self.uv_max.x - self.uv_min.x) * size[0] / (max.x - min.x);
        let step_y = (self.uv_max.y - self.uv_min.y) * size[1] / (max.y - min.y);
        let u = |x: i32| self.uv_min.x * size[0] + (x as f32 + 0.5 - min.x) * step_x;
        let v = |y: i32| self.uv_min.y * size[1] + (y as f32 + 0.5 - min.y) * step_y;
        let one_to_one = (step_x - 1.0).abs() < 0.01 && (step_y - 1.0).abs() < 0.01;

        for y in area.y0..area.y1 {
            let v = v(y);
            let row = canvas.row(y, area.x0, area.x1);
            if one_to_one || !texture.smooth {
                let line = (v.max(0.0) as usize).min(texture.height - 1) * texture.width;
                for (x, pixel) in (area.x0..).zip(row) {
                    let column = (u(x).max(0.0) as usize).min(texture.width - 1);
                    let texel = texture.image.pixels()[line + column];
                    if texel != Color32::TRANSPARENT {
                        *pixel = blend(*pixel, multiply(texel, self.color));
                    }
                }
            } else {
                for (x, pixel) in (area.x0..).zip(row) {
                    *pixel = blend(*pixel, multiply(texture.bilinear(u(x), v), self.color));
                }
            }
        }
    }
}

/// Merkezi `edge`in sağında (altında) kalan ilk piksel. Komşu iki şekil aynı kenarı
/// paylaşınca her piksel tam olarak birine düşer: ne boşluk kalır ne çift boyanır.
fn first_pixel(edge: f32) -> i32 {
    (edge - 0.5).ceil() as i32
}

fn paint_triangle(
    canvas: &mut Canvas<'_>,
    clip: Area,
    vertices: [&Vertex; 3],
    texture: &Texture,
    scale: f32,
) {
    let p = vertices.map(|v| v.pos * scale);
    let (e1, e2) = (p[1] - p[0], p[2] - p[0]);
    let double_area = e1.x * e2.y - e2.x * e1.y;
    if double_area.abs() < 1e-6 {
        return;
    }
    let top = p[0].y.min(p[1].y).min(p[2].y);
    let bottom = p[0].y.max(p[1].y).max(p[2].y);

    let flat_color = vertices.iter().all(|v| v.color == vertices[0].color);
    let flat_uv = vertices.iter().all(|v| v.uv == vertices[0].uv);
    let flat_texel = texture.nearest(vertices[0].uv);

    // Bir değerin x ve y yönünde piksel başına ne kadar değiştiği.
    let slope = |a: f32, b: f32, c: f32| {
        let (b, c) = (b - a, c - a);
        [(b * e2.y - c * e1.y) / double_area, (c * e1.x - b * e2.x) / double_area]
    };
    let colors = vertices.map(|v| v.color.to_array().map(f32::from));
    let color_slope: [[f32; 2]; 4] =
        std::array::from_fn(|i| slope(colors[0][i], colors[1][i], colors[2][i]));
    let size = [texture.width as f32, texture.height as f32];
    let uv = vertices.map(|v| [v.uv.x * size[0], v.uv.y * size[1]]);
    let uv_slope: [[f32; 2]; 2] = std::array::from_fn(|i| slope(uv[0][i], uv[1][i], uv[2][i]));

    for y in first_pixel(top).max(clip.y0)..first_pixel(bottom).min(clip.y1) {
        let center = y as f32 + 0.5;
        let (mut left, mut right) = (f32::INFINITY, f32::NEG_INFINITY);
        for (a, b) in [(p[0], p[1]), (p[1], p[2]), (p[2], p[0])] {
            // Kenarı hep aynı yönde hesapla ki komşu üçgende de birebir aynı sayı çıksın.
            let (a, b) = if (a.y, a.x) <= (b.y, b.x) { (a, b) } else { (b, a) };
            if a.y <= center && center < b.y {
                let x = a.x + (center - a.y) * (b.x - a.x) / (b.y - a.y);
                left = left.min(x);
                right = right.max(x);
            }
        }
        let (x0, x1) = (first_pixel(left).max(clip.x0), first_pixel(right).min(clip.x1));
        if x0 >= x1 {
            continue;
        }
        let row = canvas.row(y, x0, x1);
        if flat_color && flat_uv {
            fill(row, multiply(flat_texel, vertices[0].color));
            continue;
        }

        let (dx, dy) = (x0 as f32 + 0.5 - p[0].x, center - p[0].y);
        let start = |base: f32, slope: [f32; 2]| base + slope[0] * dx + slope[1] * dy;
        let mut color: [f32; 4] = std::array::from_fn(|i| start(colors[0][i], color_slope[i]));
        let mut at: [f32; 2] = std::array::from_fn(|i| start(uv[0][i], uv_slope[i]));
        for (x, pixel) in (x0..).zip(row) {
            // Geniş renk geçişlerinde basamak görünmesin diye küçük, düzenli bir titreme.
            let round = 0.5 + DITHER[(y & 3) as usize][(x & 3) as usize];
            let [r, g, b, a] = color.map(|c| (c + round) as u8);
            let tint = Color32::from_rgba_premultiplied(r, g, b, a);
            let texel = if flat_uv { flat_texel } else { texture.bilinear(at[0], at[1]) };
            *pixel = blend(*pixel, multiply(texel, tint));
            for i in 0..4 {
                color[i] += color_slope[i][0];
            }
            at[0] += uv_slope[0][0];
            at[1] += uv_slope[1][0];
        }
    }
}

/// 4x4 Bayer deseni, -0.47 ile +0.47 arası.
const DITHER: [[f32; 4]; 4] = {
    const ORDER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    let mut out = [[0.0; 4]; 4];
    let mut i = 0;
    while i < 16 {
        out[i / 4][i % 4] = ORDER[i / 4][i % 4] as f32 / 16.0 - 0.47;
        i += 1;
    }
    out
};

impl Texture {
    fn nearest(&self, uv: Pos2) -> Color32 {
        let x = (uv.x * self.width as f32).max(0.0) as usize;
        let y = (uv.y * self.height as f32).max(0.0) as usize;
        self.image.pixels()[y.min(self.height - 1) * self.width + x.min(self.width - 1)]
    }

    /// En yakın dört pikselin ağırlıklı ortalaması; konum piksel cinsinden.
    fn bilinear(&self, x: f32, y: f32) -> Color32 {
        let x = (x - 0.5).clamp(0.0, (self.width - 1) as f32);
        let y = (y - 0.5).clamp(0.0, (self.height - 1) as f32);
        let (left, top) = (x as usize, y as usize);
        let right = (left + 1).min(self.width - 1);
        let bottom = (top + 1).min(self.height - 1);
        let (fx, fy) = (x - left as f32, y - top as f32);
        let pixels = self.image.pixels();
        let get = |x: usize, y: usize| pixels[y * self.width + x].to_array().map(f32::from);
        let corners = [get(left, top), get(right, top), get(left, bottom), get(right, bottom)];
        let weights = [(1.0 - fx) * (1.0 - fy), fx * (1.0 - fy), (1.0 - fx) * fy, fx * fy];
        let mix: [f32; 4] = std::array::from_fn(|channel| {
            corners.iter().zip(weights).map(|(c, w)| c[channel] * w).sum::<f32>()
        });
        let [r, g, b, a] = mix.map(|c| (c + 0.5) as u8);
        Color32::from_rgba_premultiplied(r, g, b, a)
    }
}

fn pack([r, g, b, _]: [u8; 4]) -> u32 {
    u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
}

/// x / 255, yuvarlayarak ve bölme yapmadan.
#[inline]
fn div255(x: u32) -> u32 {
    ((x + 128) * 257) >> 16
}

#[inline]
fn multiply(a: Color32, b: Color32) -> Color32 {
    if a == Color32::WHITE {
        return b;
    }
    if b == Color32::WHITE {
        return a;
    }
    let (a, b) = (a.to_array(), b.to_array());
    let c: [u8; 4] = std::array::from_fn(|i| div255(u32::from(a[i]) * u32::from(b[i])) as u8);
    Color32::from_rgba_premultiplied(c[0], c[1], c[2], c[3])
}

/// Renkler alfa ile önceden çarpılmış: sonuç = üst + alt * (1 - alfa).
#[inline]
fn blend(below: u32, above: Color32) -> u32 {
    let [r, g, b, a] = above.to_array();
    if a == 255 {
        return pack([r, g, b, a]);
    }
    let keep = 255 - u32::from(a);
    let channel = |shift: u32, add: u8| {
        (div255((below >> shift & 0xff) * keep) + u32::from(add)).min(255) << shift
    };
    channel(16, r) | channel(8, g) | channel(0, b)
}

fn fill(row: &mut [u32], color: Color32) {
    match color.a() {
        255 => row.fill(pack(color.to_array())),
        0 if color == Color32::TRANSPARENT => {}
        _ => row.iter_mut().for_each(|pixel| *pixel = blend(*pixel, color)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Rect, pos2};

    const FULL: Area = Area { x0: 0, y0: 0, x1: 16, y1: 16 };

    fn white() -> Texture {
        let image = Arc::new(ColorImage::filled([1, 1], Color32::WHITE));
        Texture { width: 1, height: 1, image, smooth: true }
    }

    fn draw(mesh: &Mesh, clip: Area) -> Vec<u32> {
        let mut pixels = vec![0; 16 * 16];
        let mut canvas = Canvas { pixels: &mut pixels, width: 16, top: 0 };
        paint_mesh(&mut canvas, clip, mesh, &white(), 1.0);
        pixels
    }

    fn count(pixels: &[u32], value: u32) -> usize {
        pixels.iter().filter(|p| **p == value).count()
    }

    #[test]
    fn blends_premultiplied_colors() {
        assert_eq!(blend(0x00ff_ffff, Color32::from_black_alpha(255)), 0);
        assert_eq!(blend(0x0012_3456, Color32::TRANSPARENT), 0x0012_3456);
        assert_eq!(blend(0, Color32::from_white_alpha(128)), 0x0080_8080);
    }

    #[test]
    fn quads_respect_clipping() {
        let mut mesh = Mesh::default();
        mesh.add_colored_rect(Rect::from_min_max(pos2(2.0, 2.0), pos2(10.0, 6.0)), Color32::RED);
        assert_eq!(count(&draw(&mesh, FULL), 0x00ff_0000), 8 * 4);
        let clip = Area { x0: 0, y0: 0, x1: 4, y1: 16 };
        assert_eq!(count(&draw(&mesh, clip), 0x00ff_0000), 2 * 4);
    }

    /// Yarı saydam bir şekil, ortak kenarı olan üçgenlere bölününce iz bırakmamalı.
    #[test]
    fn neighbouring_triangles_have_no_seams() {
        let half = Color32::from_white_alpha(128);
        let mut mesh = Mesh::default();
        let center = pos2(8.3, 7.7);
        let ring = (0..7).map(|i| center + 6.4 * egui::Vec2::angled(i as f32 * 0.9));
        mesh.colored_vertex(center, half);
        ring.for_each(|p| mesh.colored_vertex(p, half));
        (1..7).for_each(|i| mesh.add_triangle(0, i, i + 1));
        let pixels = draw(&mesh, FULL);
        assert!(count(&pixels, 0x0080_8080) > 60);
        assert!(pixels.iter().all(|&p| p == 0 || p == 0x0080_8080), "çift boyanan piksel var");
    }

    #[test]
    fn only_changed_parts_are_damaged() {
        let part = |x: f32, color| {
            let rect = Rect::from_min_size(pos2(x, 0.0), egui::vec2(4.0, 4.0));
            ClippedShape::new(rect, egui::Shape::rect_filled(rect, 0.0, color))
        };
        let mut renderer = Renderer::default();
        let mut damage = |shapes: &[ClippedShape]| renderer.damage((16, 16), 1.0, shapes.to_vec());
        let (red, blue) = (part(0.0, Color32::RED), part(8.0, Color32::BLUE));
        assert_eq!(damage(&[red.clone(), part(8.0, Color32::RED)]), [FULL]);
        assert_eq!(damage(&[red.clone(), part(8.0, Color32::RED)]), []);
        let right = Area { x0: 8, y0: 0, x1: 12, y1: 4 };
        assert_eq!(damage(&[red.clone(), blue.clone()]), [right]);
        // Araya giren şekil, ondan sonrakilerin de yeniden çizilmesine yol açmamalı.
        let middle = part(4.0, Color32::GREEN);
        assert_eq!(damage(&[red, middle, blue]), [Area { x0: 4, y0: 0, x1: 8, y1: 4 }]);
    }

    /// Fare gezinirken yalnızca değişen yerleri çizmek, her kareyi baştan çizmekle
    /// aynı görüntüyü vermeli. İpucu kutusu, kayan liste ve sönen renkler de dahil.
    #[test]
    fn partial_redraws_leave_no_traces() {
        const SIZE: (usize, usize) = (320, 240);
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let (mut partial, mut full) = (Renderer::default(), Renderer::default());
        let mut on_screen = vec![0; SIZE.0 * SIZE.1];
        let mut skipped = 0;
        for frame in 0..90 {
            let at = pos2(20.0 + (frame / 30) as f32 * 40.0, 30.0 + (frame % 30 / 10) as f32 * 24.0);
            let mut events = vec![egui::Event::PointerMoved(at)];
            if frame % 30 == 29 {
                let (unit, delta) = (egui::MouseWheelUnit::Point, egui::vec2(0.0, -40.0));
                let (phase, modifiers) = (egui::TouchPhase::Move, egui::Modifiers::NONE);
                let source = egui::MouseWheelSource::Wheel;
                events.push(egui::Event::MouseWheel { unit, delta, phase, modifiers, source });
            }
            let screen = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(320.0, 240.0));
            let time = Some(f64::from(frame) * 0.1);
            let input =
                egui::RawInput { screen_rect: Some(screen), time, events, ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| {
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    for i in 0..20 {
                        let _ = ui.button(format!("Şarkı {i}")).on_hover_text("İpucu");
                    }
                });
            });

            let mut fresh = vec![0; SIZE.0 * SIZE.1];
            full.forget();
            for (renderer, pixels) in [(&mut partial, &mut on_screen), (&mut full, &mut fresh)] {
                renderer.update_textures(&output.textures_delta);
                let areas = renderer.damage(SIZE, 1.0, output.shapes.clone());
                skipped += usize::from(areas != [Area { x0: 0, y0: 0, x1: 320, y1: 240 }]);
                let primitives = ctx.tessellate(renderer.shapes_in(&areas), 1.0);
                let mut canvas = Canvas { pixels, width: SIZE.0, top: 0 };
                for area in areas {
                    renderer.paint(&mut canvas, area, Color32::BLACK, 1.0, &primitives);
                }
                renderer.free_textures(&output.textures_delta);
            }
            output.textures_delta.clear();

            // Renk geçişleri satırın neresinden başlandığına göre 1-2 birim oynayabilir.
            let close = |a: &u32, b: &u32| {
                a.to_le_bytes().iter().zip(b.to_le_bytes()).all(|(a, b)| a.abs_diff(b) <= 2)
            };
            let wrong = on_screen.iter().zip(&fresh).filter(|(a, b)| !close(a, b)).count();
            assert_eq!(wrong, 0, "{frame}. karede {wrong} piksel yanlış");
        }
        assert!(skipped > 60, "yalnızca {skipped} karede kısmi çizim yapıldı");
    }

    #[test]
    fn strips_add_up_to_the_whole() {
        let color = |i: u8| Color32::from_rgba_unmultiplied(250, 40 * i, 90, 120 + 40 * i);
        let mut mesh = Mesh::default();
        mesh.colored_vertex(pos2(1.0, 0.5), color(0));
        mesh.colored_vertex(pos2(15.0, 6.0), color(1));
        mesh.colored_vertex(pos2(4.0, 15.5), color(2));
        mesh.add_triangle(0, 1, 2);
        mesh.add_colored_rect(Rect::from_min_max(pos2(2.0, 3.0), pos2(9.0, 14.0)), color(3));
        let mut pieces = Vec::new();
        for top in [0, 5, 10, 15] {
            let clip = Area { y0: top, y1: (top + 5).min(16), ..FULL };
            let mut pixels = vec![0; 16 * (clip.y1 - top) as usize];
            paint_mesh(&mut Canvas { pixels: &mut pixels, width: 16, top }, clip, &mesh, &white(), 1.0);
            pieces.extend(pixels);
        }
        assert_eq!(pieces, draw(&mesh, FULL));
    }

    #[test]
    fn overlapping_areas_merge() {
        let area = |x0, x1| Area { x0, y0: 0, x1, y1: 4 };
        let mut areas = Vec::new();
        [area(0, 4), area(8, 12), area(5, 5)].into_iter().for_each(|a| add_area(&mut areas, a));
        assert_eq!(areas, [area(0, 4), area(8, 12)]);
        add_area(&mut areas, area(3, 9));
        assert_eq!(areas, [area(0, 12)]);
    }
}
