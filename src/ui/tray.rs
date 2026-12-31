//! Saatin yanındaki simgenin menüsünün içi: çalan şarkı, düğmeleri, "aç" ve "çık".

use egui::epaint::{Mesh, Vertex};
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Color32, CornerRadius, Id, Rect, Sense, Shape, Stroke, StrokeKind, TextureHandle, Ui, Vec2, pos2, vec2};

use super::player::{play_button, skip_button};
use super::widgets::{line, paint_item};
use crate::covers;
use crate::flyout::RADIUS;
use crate::theme::{self, colors};
use crate::tray::{Now, Press};
use crate::{fonts, icons};

const WIDTH: f32 = 300.0;
/// Satırların menünün kenarına payı.
const EDGE: f32 = 8.0;
/// Kapağın ve yazıların kenara payı.
const INSET: f32 = 16.0;
pub const COVER: f32 = 56.0;
const CONTROLS: f32 = 60.0;
const ITEM: f32 = 36.0;

pub fn size(now: &Now) -> Vec2 {
    vec2(WIDTH, line_below(now) + 1.0 + EDGE + 2.0 * ITEM + EDGE)
}

/// Şarkıyla alttaki satırları ayıran çizginin yeri.
fn line_below(now: &Now) -> f32 {
    INSET + COVER + if now.song.is_some() { CONTROLS } else { INSET }
}

/// `cover` çalan şarkının kapağı ve rengi; henüz gelmediyse `None`.
pub fn draw(ui: &mut Ui, now: &Now, cover: Option<(&TextureHandle, Color32)>) -> Option<Press> {
    let c = colors();
    let ctx = ui.ctx().clone();
    let area = ui.max_rect();
    let line_y = area.top() + line_below(now);
    let shade = |name: &str, target: f32| ctx.animate_value_with_time(Id::unique(("tray", name)), target, 0.2);

    // Kapağın rengi üstten vurup çizgiye kadar söner. Yenisi gelene kadar eskisi kalsın.
    let kept = Id::unique("tray tint");
    let old = ctx.data(|data| data.get_temp::<Color32>(kept));
    let tint = if now.song.is_some() { cover.map(|(_, tint)| tint).or(old) } else { None };
    ctx.data_mut(|data| match tint {
        Some(tint) => _ = data.insert_temp(kept, tint),
        None => data.remove::<Color32>(kept),
    });
    let top = match tint.filter(|_| now.glow) {
        Some(tint) => c.lit(c.raised, theme::glow(tint, c.dark), 0.6),
        None => c.raised,
    };
    let part = |name: &str, i: usize| shade(name, f32::from(top[i])).round() as u8;
    let top = Color32::from_rgb(part("r", 0), part("g", 1), part("b", 2));
    if top != c.raised {
        let light = Rect::from_min_max(area.min, pos2(area.right(), line_y));
        let corners = [
            (light.left_top(), top),
            (light.right_top(), top),
            (light.left_bottom(), c.raised),
            (light.right_bottom(), c.raised),
        ];
        let vertex = |(pos, color)| Vertex { pos, uv: egui::epaint::WHITE_UV, color };
        let vertices = corners.map(vertex).into();
        let mesh = Mesh { vertices, indices: vec![0, 1, 2, 2, 1, 3], ..Mesh::default() };
        ui.painter().add(Shape::mesh(mesh));
    }

    let place = Rect::from_min_size(area.min + vec2(INSET, INSET), vec2(COVER, COVER));
    let corner = CornerRadius::same(covers::radius(COVER) as u8);
    let seen = ctx.animate_bool_with_time(Id::unique(("tray cover", &now.song)), cover.is_some(), 0.15);
    if seen < 1.0 {
        ui.painter().rect_filled(place, corner, c.over(18));
        icons::paint(ui, icons::MUSIC, place.center(), 24.0, c.muted.gamma_multiply(1.0 - seen));
    }
    if let Some((texture, _)) = cover {
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        ui.painter().image(texture.id(), place, whole, Color32::WHITE.gamma_multiply(seen));
    }

    let left = place.right() + 14.0;
    let width = area.right() - INSET - left;
    let (title, about) = match &now.song {
        Some(song) => (song.title.as_str(), song.artist.as_str()),
        None => ("Tını", "Çalan şarkı yok"),
    };
    // Uzun adlar ikinci satıra geçer, ona da sığmazsa … ile biter.
    let mut job = LayoutJob::single_section(title.into(), TextFormat::simple(fonts::bold(14.5), c.text));
    job.wrap = TextWrapping { max_rows: 2, ..TextWrapping::wrap_at_width(width) };
    let title = ui.painter().layout_job(job);
    let about = line(ui, about, fonts::regular(13.0), c.muted, width);
    let start = place.center().y - (title.size().y + 1.0 + about.size().y) / 2.0;
    let below = start + title.size().y + 1.0;
    ui.painter().galley(pos2(left, start), title, c.text);
    ui.painter().galley(pos2(left, below), about, c.muted);

    let mut press = None;
    if now.song.is_some() {
        let middle = pos2(area.center().x, place.bottom() + CONTROLS / 2.0 + 1.0);
        let aside = vec2(54.0, 0.0);
        if skip_button(ui, -1.0, middle - aside, true) {
            press = Some(Press::Previous);
        }
        if play_button(ui, &now.phase, middle) {
            press = Some(Press::Toggle);
        }
        if skip_button(ui, 1.0, middle + aside, now.has_next) {
            press = Some(Press::Next);
        }
    }

    let rule = Rect::from_min_max(pos2(area.left(), line_y), pos2(area.right(), line_y + 1.0));
    ui.painter().rect_filled(rule, CornerRadius::ZERO, c.over(24));
    let items = [(icons::PROGRAM, "Tını'yı aç", Press::Open), (icons::QUIT, "Çık", Press::Quit)];
    for (i, (icon, text, item)) in items.into_iter().enumerate() {
        let min = pos2(area.left() + EDGE, rule.bottom() + EDGE + i as f32 * ITEM);
        let row = Rect::from_min_size(min, vec2(WIDTH - 2.0 * EDGE, ITEM));
        let response = ui.interact(row, ui.scope_id().with(text), Sense::click());
        paint_item(ui, icon, text, &response);
        if response.clicked() {
            press = Some(item);
        }
    }

    // Klavyeyle gezilirken seçili olan belli olsun.
    let focused = ui.memory(|memory| memory.focused()).and_then(|id| ctx.read_response(id));
    if let Some(focused) = focused {
        let radius = if focused.rect.width() > 60.0 { 6.0 } else { focused.rect.width() / 2.0 + 2.0 };
        let around = focused.rect.expand(if radius > 6.0 { 2.0 } else { 0.0 });
        ui.painter().rect_stroke(around, radius, Stroke::new(1.5, c.text), StrokeKind::Inside);
    }
    ui.painter().rect_stroke(area, RADIUS, Stroke::new(1.0, c.over(34)), StrokeKind::Inside);
    press
}

#[cfg(all(test, windows))]
mod tests {
    use egui::{ColorImage, Context, Event, Key, Modifiers, PointerButton, Pos2, TextureOptions};

    use super::*;
    use crate::app::Phase;
    use crate::flyout::picture;
    use crate::settings::{Settings, Theme};
    use crate::tray::Song;

    fn now(theme: Theme, title: &str) -> Now {
        let settings = Settings { theme, ..Settings::default() };
        let colors = theme::choose(&Context::default(), &settings);
        let song = (!title.is_empty()).then(|| Song {
            title: title.into(),
            artist: "LaraWaves!".into(),
            thumb: None,
        });
        Now { song, phase: Phase::Playing, has_next: true, colors, glow: true }
    }

    fn click(pos: Pos2) -> Vec<Vec<Event>> {
        let button = |pressed| {
            let (button, modifiers) = (PointerButton::Primary, Modifiers::NONE);
            vec![Event::PointerButton { pos, button, pressed, modifiers }]
        };
        vec![vec![], vec![Event::PointerMoved(pos)], button(true), button(false), vec![]]
    }

    fn pressed(now: &Now, events: Vec<Vec<Event>>) -> Vec<Press> {
        let mut found = Vec::new();
        picture(size(now), 1.0, [0; 3], events, |ui| found.extend(draw(ui, now, None)));
        found
    }

    #[test]
    fn every_button_answers() {
        let playing = now(Theme::Dark, "Şarkı");
        let bottom = size(&playing).y;
        for (x, y, press) in [
            (96.0, 103.0, Press::Previous),
            (150.0, 103.0, Press::Toggle),
            (204.0, 103.0, Press::Next),
            (280.0, bottom - 8.0 - 54.0, Press::Open),
            (20.0, bottom - 8.0 - 18.0, Press::Quit),
        ] {
            assert_eq!(pressed(&playing, click(pos2(x, y))), [press]);
        }
        assert_eq!(pressed(&playing, click(pos2(150.0, 40.0))), [], "şarkının adı düğme değil");
        let last = Now { has_next: false, ..playing };
        assert_eq!(pressed(&last, click(pos2(204.0, 103.0))), [], "sonraki yokken");
        let silent = now(Theme::Dark, "");
        let bottom = size(&silent).y;
        assert!(bottom < size(&last).y);
        assert_eq!(pressed(&silent, click(pos2(150.0, bottom - 62.0))), [Press::Open]);
    }

    #[test]
    fn keyboard_reaches_every_button() {
        let playing = now(Theme::Dark, "Şarkı");
        let key = |key| {
            let one = |pressed| {
                let (repeat, modifiers) = (false, Modifiers::NONE);
                vec![Event::Key { key, physical_key: None, pressed, repeat, modifiers }]
            };
            [one(true), one(false)]
        };
        let all = [Press::Previous, Press::Toggle, Press::Next, Press::Open, Press::Quit];
        for (i, press) in all.into_iter().enumerate() {
            let mut events = vec![vec![]];
            (0..=i).for_each(|_| events.extend(key(Key::Tab)));
            events.extend(key(Key::Enter));
            assert_eq!(pressed(&playing, events), [press]);
        }
    }

    #[test]
    #[ignore = "TINI_RESIM klasörüne resim yazar"]
    fn resim_tepsi() {
        let folder = std::path::PathBuf::from(std::env::var_os("TINI_RESIM").unwrap());
        let long = "Aşk Hikâyesi 2.0 Merve Özbey X Organize X LvbelC5 (Alper Tepe Remix)";
        let still = || vec![vec![]; 4];
        let tab = Event::Key {
            key: Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let none = Pos2::new(-50.0, -50.0);
        for (name, theme, title, scale, over, focus, tint) in [
            ("koyu", Theme::Dark, "Tek", 1.0, none, false, Some([190, 60, 40])),
            ("koyu-uzun", Theme::Dark, long, 1.5, pos2(150.0, 170.0), false, Some([60, 90, 200])),
            ("koyu-bekliyor", Theme::Dark, long, 1.0, pos2(204.0, 103.0), false, None),
            ("koyu-klavye", Theme::Dark, "Sevişmeden Uyumayalım", 1.0, none, true, Some([200, 170, 60])),
            ("koyu-bos", Theme::Dark, "", 1.0, none, false, None),
            ("acik", Theme::Light, long, 1.0, pos2(150.0, 170.0), false, Some([190, 60, 40])),
            ("acik-bos", Theme::Light, "", 1.0, none, false, None),
        ] {
            let now = now(theme, title);
            let mut events = still();
            events.push(vec![Event::PointerMoved(over)]);
            if focus {
                (0..2).for_each(|_| events.push(vec![tab.clone()]));
            }
            events.extend(still());
            let side = (COVER * scale) as usize;
            let mut texture = None;
            let ground = if now.colors.dark { [30, 32, 38] } else { [200, 214, 230] };
            let picture = picture(size(&now), scale, ground, events, |ui| {
                let cover = tint.map(|[r, g, b]: [u8; 3]| {
                    let texture = texture.get_or_insert_with(|| {
                        let pixel = |i: usize| {
                            let fade = 0.35 + 0.65 * (i / side + i % side) as f32 / (2 * side) as f32;
                            Color32::from_rgb(r, g, b).gamma_multiply(fade).to_opaque()
                        };
                        let pixels = (0..side * side).map(pixel).collect();
                        let image = ColorImage::new([side, side], pixels);
                        ui.ctx().load_texture("cover", image, TextureOptions::LINEAR)
                    });
                    (&*texture, Color32::from_rgb(r, g, b))
                });
                draw(ui, &now, cover);
            });
            picture.save(folder.join(format!("tepsi-{name}.png"))).unwrap();
        }
    }
}
