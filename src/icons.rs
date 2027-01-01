//! Simgeler: `icons` klasöründeki SVG'ler, programın içine gömülü.
//!
//! SVG'nin yalnızca bu simgelerin kullandığı kadarını okuyoruz: `path`, `circle` ve `rect`.
//! Her simge, ekranda duracağı piksel boyunda bir kez çizilip resim olarak saklanıyor;
//! rengi sonradan veriliyor.

use egui::{Color32, ColorImage, Id, Pos2, Rect, TextureHandle, TextureOptions, Ui, pos2, vec2};

/// Bütün simgeler bu kenarda bir karenin içine çizildi.
const GRID: f32 = 20.0;
/// Küçük boylarda çizgiler bundan (piksel) ince olmasın, silik görünüyor.
const THINNEST: f32 = 1.3;

#[derive(Clone, Copy)]
pub struct Icon {
    pub name: &'static str,
    svg: &'static str,
}

macro_rules! icons {
    ($($name:ident $file:literal)*) => {
        // Birkaçı yalnızca bir sistemde çiziliyor; ötekinde boşta kalınca derleyici uyarmasın.
        $(#[allow(dead_code)]
        pub const $name: Icon = Icon { name: $file, svg: include_str!(concat!("../icons/", $file, ".svg")) };)*
        #[cfg(test)]
        const ALL: &[Icon] = &[$($name),*];
    };
}

icons! {
    MENU "menu"
    DOWN "down"
    UP "up"
    LEFT "left"
    RIGHT "right"
    BACK "back"
    CLOSE "close"
    MINIMIZE "minimize"
    MAXIMIZE "maximize"
    RESTORE "restore"
    MORE "more"
    SETTINGS "settings"
    SEARCH "search"
    CHECK "check"
    ADD "add"
    VOLUME "volume"
    VOLUME_LOW "volume-low"
    MUTE "mute"
    EQUALIZER "equalizer"
    SHUFFLE "shuffle"
    REPEAT "repeat"
    REPEAT_ONE "repeat-one"
    PLAY "play"
    PAUSE "pause"
    NEXT "next"
    PREVIOUS "previous"
    LIKE "like"
    LIKE_ON "like-on"
    DISLIKE "dislike"
    DISLIKE_ON "dislike-on"
    HOME "home"
    HOME_ON "home-on"
    EXPLORE "explore"
    EXPLORE_ON "explore-on"
    LIBRARY "library"
    LIBRARY_ON "library-on"
    STATS "stats"
    STATS_ON "stats-on"
    HISTORY "history"
    PERSON "person"
    SIGN_OUT "sign-out"
    PALETTE "palette"
    MUSIC "music"
    TEMPO "tempo"
    ALARM "alarm"
    SLEEP "sleep"
    PROGRAM "program"
    SPEED "speed"
    LOCK "lock"
    RADIO "radio"
    NEXT_UP "next-up"
    ENQUEUE "enqueue"
    ALBUM "album"
    EDIT "edit"
    DELETE "delete"
    LINK "link"
    INFO "info"
    QUIT "quit"
}

/// Simgeyi `center` ortada kalacak biçimde, `size` kenarlı bir kareye çizer.
pub fn paint(ui: &Ui, icon: Icon, center: Pos2, size: f32, color: Color32) {
    let ctx = ui.ctx();
    let scale = ctx.pixels_per_point();
    let pixels = (size * scale).round().max(1.0);
    let id = Id::NULL.with(("icon", icon.name, pixels as u32));
    let texture = ctx.data(|data| data.get_temp::<TextureHandle>(id)).unwrap_or_else(|| {
        let side = pixels as usize;
        let gray = draw(&read(icon.svg), side).into_iter().map(Color32::from_white_alpha).collect();
        let texture = ctx.load_texture(icon.name, ColorImage::new([side, side], gray), TextureOptions::LINEAR);
        ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
        texture
    });
    // Ekranın piksellerine tam otursun; yoksa çizgiler bulanıklaşır.
    let corner = |at: f32| (at * scale - pixels / 2.0).round() / scale;
    let rect = Rect::from_min_size(pos2(corner(center.x), corner(center.y)), vec2(pixels, pixels) / scale);
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    ui.painter().image(texture.id(), rect, whole, color);
}

type Point = [f32; 2];

/// SVG'deki bir parça, küçük düz çizgilere bölünmüş.
struct Shape {
    lines: Vec<(Point, Point)>,
    filled: bool,
    /// İç içe çizgilerde içi dışı `evenodd` kuralıyla mı ayrılıyor?
    even_odd: bool,
    /// Çizginin kalınlığı; çizgisi yoksa 0.
    stroke: f32,
}

fn read(svg: &str) -> Vec<Shape> {
    let mut shapes = Vec::new();
    let mut root = "";
    for tag in svg.split('<').skip(1) {
        let (name, _) = tag.split_once([' ', '>', '/']).unwrap_or((tag, ""));
        // Parçada yazmayan özellik en dıştaki `<svg>`den gelir.
        let find = |key: &str| attribute(tag, key).or_else(|| attribute(root, key));
        let number = |key: &str| find(key).and_then(|value| value.parse().ok()).unwrap_or(0.0);
        let lines = match name {
            "svg" => {
                root = tag;
                continue;
            }
            "path" => path(find("d").unwrap_or_default()),
            "circle" => {
                let (x, y, r) = (number("cx"), number("cy"), number("r"));
                path(&format!("M{} {y}A{r} {r} 0 0 1 {} {y}A{r} {r} 0 0 1 {} {y}Z", x - r, x + r, x - r))
            }
            "rect" => {
                let (x, y, w, h, r) = (number("x"), number("y"), number("width"), number("height"), number("rx"));
                let (right, bottom) = (x + w, y + h);
                let arc = format!("A{r} {r} 0 0 1");
                path(&format!(
                    "M{} {y}H{}{arc} {right} {}V{}{arc} {} {bottom}H{}{arc} {x} {}V{}{arc} {} {y}Z",
                    x + r, right - r, y + r, bottom - r, right - r, x + r, bottom - r, y + r, x + r,
                ))
            }
            _ => continue,
        };
        let on = |key: &str| find(key).is_some_and(|value| value != "none");
        shapes.push(Shape {
            lines,
            filled: on("fill"),
            even_odd: find("fill-rule") == Some("evenodd"),
            stroke: if on("stroke") { number("stroke-width") } else { 0.0 },
        });
    }
    shapes
}

fn attribute<'a>(tag: &'a str, key: &str) -> Option<&'a str> {
    let (_, rest) = tag.split_once(&format!(" {key}=\""))?;
    rest.split_once('"').map(|(value, _)| value)
}

/// `d` özelliğindeki komutları düz çizgilere çevirir. Eğriler yeterince sık bölünüyor ki
/// büyük boyda da köşeleri görünmesin.
fn path(d: &str) -> Vec<(Point, Point)> {
    const STEPS: usize = 16;
    let mut lines = Vec::new();
    let (mut now, mut start) = ([0.0; 2], [0.0; 2]);
    let mut rest = d.trim_start();
    while let Some(command) = rest.chars().next() {
        let end = rest[1..].find(|c: char| c.is_ascii_alphabetic()).map_or(rest.len(), |i| i + 1);
        let numbers = numbers(&rest[1..end]);
        rest = &rest[end..];
        // Küçük harfli komutlarda sayılar bulunulan noktaya göre.
        let relative = command.is_ascii_lowercase();
        let to = |now: Point, x: f32, y: f32| if relative { [now[0] + x, now[1] + y] } else { [x, y] };
        let mut line = |now: &mut Point, next: Point| {
            lines.push((*now, next));
            *now = next;
        };
        match command.to_ascii_uppercase() {
            'M' => {
                for (i, &[x, y]) in numbers.as_chunks().0.iter().enumerate() {
                    let next = to(now, x, y);
                    if i == 0 {
                        (now, start) = (next, next);
                    } else {
                        line(&mut now, next);
                    }
                }
            }
            'L' => {
                for &[x, y] in numbers.as_chunks().0 {
                    let next = to(now, x, y);
                    line(&mut now, next);
                }
            }
            'H' | 'V' => {
                let axis = usize::from(command.eq_ignore_ascii_case(&'V'));
                for value in numbers {
                    let mut next = now;
                    next[axis] = if relative { now[axis] + value } else { value };
                    line(&mut now, next);
                }
            }
            'C' => {
                for part in numbers.as_chunks::<6>().0 {
                    let from = now;
                    let [a, b, end] = [0, 2, 4].map(|i| to(from, part[i], part[i + 1]));
                    for i in 1..=STEPS {
                        let t = i as f32 / STEPS as f32;
                        let u = 1.0 - t;
                        let mix = |k: usize| {
                            u * u * u * from[k] + 3.0 * u * u * t * a[k] + 3.0 * u * t * t * b[k] + t * t * t * end[k]
                        };
                        line(&mut now, [mix(0), mix(1)]);
                    }
                }
            }
            'A' => {
                // İkinci yarıçap ve eğim yalnızca elipslere gerek.
                for &[radius, _, _, large, clockwise, x, y] in numbers.as_chunks().0 {
                    let end = to(now, x, y);
                    let (center, first, sweep) = arc(now, end, radius, large != 0.0, clockwise != 0.0);
                    let radius = (now[0] - center[0]).hypot(now[1] - center[1]);
                    let steps = (sweep.abs() / 0.12).ceil().max(1.0) as usize;
                    for i in 1..=steps {
                        let angle = first + sweep * i as f32 / steps as f32;
                        line(&mut now, [center[0] + radius * angle.cos(), center[1] + radius * angle.sin()]);
                    }
                }
            }
            'Z' => line(&mut now, start),
            _ => debug_assert!(false, "bilinmeyen SVG komutu: {command}"),
        }
    }
    lines
}

/// `3-.5.75` gibi bitişik yazılmış sayıları da ayırır.
fn numbers(text: &str) -> Vec<f32> {
    let mut parts: Vec<String> = vec![String::new()];
    for c in text.chars() {
        let last = parts.last_mut().unwrap();
        match c {
            '0'..='9' => last.push(c),
            '.' if !last.contains('.') => last.push(c),
            '.' | '-' => parts.push(c.into()),
            _ => parts.push(String::new()),
        }
    }
    parts.iter().filter_map(|part| part.parse().ok()).collect()
}

/// SVG yayı iki ucu ve yarıçapıyla anlatıyor; bize merkezi, ilk açısı ve kaç radyan döndüğü
/// gerek. Yalnızca daire yayları.
fn arc(from: Point, to: Point, radius: f32, large: bool, clockwise: bool) -> (Point, f32, f32) {
    use std::f32::consts::TAU;
    let half = [(to[0] - from[0]) / 2.0, (to[1] - from[1]) / 2.0];
    let reach = half[0].hypot(half[1]).max(f32::EPSILON);
    // İki uçtan da `radius` uzaktaki nokta, uçların ortasından bu kadar yana kayık.
    let aside = (radius * radius - reach * reach).max(0.0).sqrt() / reach;
    let aside = if large == clockwise { -aside } else { aside };
    let center = [from[0] + half[0] - half[1] * aside, from[1] + half[1] + half[0] * aside];
    let angle = |point: Point| (point[1] - center[1]).atan2(point[0] - center[0]);
    let first = angle(from);
    let turn = (angle(to) - first).rem_euclid(TAU);
    (center, first, if clockwise { turn } else { turn - TAU })
}

/// Her pikselin ne kadar dolu olduğu, 0–255.
///
/// Pikselin ortasının şekle uzaklığına bakılıyor: kenardan yarım piksel içerisi dolu, yarım
/// piksel dışarısı boş, arası yumuşak. Uçlar ve köşeler kendiliğinden yuvarlak çıkıyor.
fn draw(shapes: &[Shape], side: usize) -> Vec<u8> {
    let scale = side as f32 / GRID;
    let mut pixels = vec![0.0f32; side * side];
    for shape in shapes {
        let width = shape.stroke * scale;
        // Dolu şekillerin çizgisi yalnızca köşelerini yuvarlatıyor, kalınlaşmasın.
        let half = if shape.filled || width == 0.0 { width } else { width.max(THINNEST) } / 2.0;
        let lines: Vec<_> = shape.lines.iter().map(|(a, b)| (a.map(|v| v * scale), b.map(|v| v * scale))).collect();
        for (i, pixel) in pixels.iter_mut().enumerate() {
            let at = [(i % side) as f32 + 0.5, (i / side) as f32 + 0.5];
            let mut nearest = f32::MAX;
            let mut turns = 0i32;
            for (a, b) in &lines {
                nearest = nearest.min(distance_squared(at, *a, *b));
                // Pikselden sağa giden ışını kesen çizgiler, yönüyle.
                if (a[1] > at[1]) != (b[1] > at[1]) {
                    let x = a[0] + (at[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
                    if x > at[0] {
                        turns += if b[1] > a[1] { 1 } else { -1 };
                    }
                }
            }
            let inside = shape.filled && if shape.even_odd { turns % 2 != 0 } else { turns != 0 };
            let edge = nearest.sqrt();
            let outside = if inside { -edge } else { edge } - half;
            *pixel = pixel.max((0.5 - outside).clamp(0.0, 1.0));
        }
    }
    pixels.into_iter().map(|part| (part * 255.0).round() as u8).collect()
}

fn distance_squared(at: Point, a: Point, b: Point) -> f32 {
    let along = [b[0] - a[0], b[1] - a[1]];
    let from = [at[0] - a[0], at[1] - a[1]];
    let length = along[0] * along[0] + along[1] * along[1];
    let t = if length > 0.0 { ((from[0] * along[0] + from[1] * along[1]) / length).clamp(0.0, 1.0) } else { 0.0 };
    let off = [from[0] - t * along[0], from[1] - t * along[1]];
    off[0] * off[0] + off[1] * off[1]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_every_icon() {
        for icon in ALL {
            let shapes = read(icon.svg);
            let tags = ["<path", "<circle", "<rect"].map(|tag| icon.svg.matches(tag).count());
            assert_eq!(shapes.len(), tags.iter().sum::<usize>(), "{}", icon.name);
            for shape in &shapes {
                assert!(!shape.lines.is_empty() && (shape.filled || shape.stroke > 0.0), "{}", icon.name);
                for value in shape.lines.iter().flat_map(|(a, b)| [a, b]).flatten() {
                    let room = shape.stroke / 2.0;
                    assert!((room..=GRID - room).contains(value), "{} taşıyor: {value}", icon.name);
                }
            }
            let drawn = draw(&shapes, 20);
            assert!(drawn.iter().any(|v| *v > 180) && drawn.contains(&0), "{}", icon.name);
        }
        let files = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/icons")).unwrap();
        assert_eq!(files.count(), ALL.len(), "klasörde kullanılmayan simge var");
    }

    #[test]
    fn reads_tight_numbers() {
        assert_eq!(numbers("3-.5.75 10,2"), [3.0, -0.5, 0.75, 10.0, 2.0]);
        let ends = |d| path(d).iter().map(|(_, end)| end.map(|v| (v * 100.0).round() / 100.0)).collect::<Vec<_>>();
        assert_eq!(ends("M1 1h2v2l-1 1z"), ends("M1 1H3V3L2 4Z"));
        assert_eq!(ends("M1 1h2v2l-1 1z"), [[3.0, 1.0], [3.0, 3.0], [2.0, 4.0], [1.0, 1.0]]);
        // Yarım daire üstten dolaşmalı, büyük yay uzun yolu seçmeli.
        let top = |d| path(d).iter().fold(f32::MAX, |top, (_, end)| top.min(end[1]));
        assert!((top("M2 10A8 8 0 0 1 18 10") - 2.0).abs() < 0.02);
        assert!((top("M10 18A8 8 0 1 1 18 10") - 2.0).abs() < 0.02);
        assert!(top("M10 18A8 8 0 0 0 18 10") > 9.9);
    }

    /// Dolu 10'luk karenin alanı 100, ortası delikse deliği kadar eksik çıkmalı.
    #[test]
    fn covers_the_right_area() {
        let area = |body: &str| {
            let svg = format!("<svg fill=\"currentColor\" stroke=\"none\"><path fill-rule=\"evenodd\" d=\"{body}\"/></svg>");
            draw(&read(&svg), 80).iter().map(|v| f32::from(*v) / 255.0 / 16.0).sum::<f32>()
        };
        assert!((area("M5 5H15V15H5Z") - 100.0).abs() < 0.5);
        assert!((area("M5 5H15V15H5ZM8 8H12V12H8Z") - 84.0).abs() < 0.5);
        assert!((area("M2 10A8 8 0 0 1 18 10A8 8 0 0 1 2 10Z") - 201.06).abs() < 1.0);
    }

    /// Bütün simgeler tek resimde; bakmak ve tarayıcının çizdiğiyle karşılaştırmak için.
    #[test]
    #[ignore = "TINI_RESIM klasörüne yazar"]
    fn resim_simgeler() {
        let folder = std::path::PathBuf::from(std::env::var_os("TINI_RESIM").expect("TINI_RESIM"));
        let start = std::time::Instant::now();
        for icon in ALL {
            draw(&read(icon.svg), 20);
        }
        println!("{} simge {:.1} ms", ALL.len(), start.elapsed().as_secs_f32() * 1000.0);
        for (name, ground, ink) in [("koyu", 0x21, 0xFFu8), ("acik", 0xF2, 0x0F)] {
            let (across, cell) = (12, 100);
            let rows = ALL.len().div_ceil(across);
            let mut sheet = image::GrayImage::from_pixel((across * cell) as u32, (rows * 76) as u32, image::Luma([ground]));
            for (i, icon) in ALL.iter().enumerate() {
                let (left, top) = (i % across * cell, i / across * 76);
                for (size, x, y) in [(48, 6, 12), (20, 64, 12), (16, 66, 42)] {
                    for (k, part) in draw(&read(icon.svg), size).into_iter().enumerate() {
                        let mix = f32::from(ground) + (f32::from(ink) - f32::from(ground)) * f32::from(part) / 255.0;
                        let (x, y) = (left + x + k % size, top + y + k / size);
                        sheet.put_pixel(x as u32, y as u32, image::Luma([mix as u8]));
                    }
                }
            }
            sheet.save(folder.join(format!("simgeler-{name}.png"))).unwrap();
        }
    }
}
