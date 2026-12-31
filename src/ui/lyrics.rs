//! Akan şarkı sözleri: söylenen satır parlar, yazı onu izleyerek kayar.

use std::time::{Duration, Instant};

use egui::{CornerRadius, CursorIcon, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use super::widgets::*;
use crate::app::Lazy;
use crate::fonts;
use crate::lyrics::Lyrics;
use crate::theme::colors;

/// Sözlerin nereye kaydırıldığı.
#[derive(Default)]
pub struct Follow {
    /// Hangi şarkıda, kaçıncı pikselde?
    at: Option<(String, f32)>,
    /// Kullanıcı elle kaydırdı; bu ana kadar yerini bozma.
    free_until: Option<Instant>,
}

/// Elle kaydırdıktan bu kadar sonra yeniden şarkının peşine düşer.
const PATIENCE: Duration = Duration::from_secs(4);
const GAP: f32 = 18.0;
/// Söylenen satır alanın bu kadar altında durur.
const HEIGHT: f32 = 0.38;

/// Çeviri, satırının hemen altında.
const UNDER: f32 = 3.0;

/// Tıklanan satırın saniyesini döner. `turkish`: satırların Türkçesi, yoksa boş. `now`: şarkının bulunduğu saniye, `speed`: kaç kat
/// hızda ilerlediği; duruyorsa 0.
pub fn view(
    ui: &mut Ui,
    song: &str,
    lyrics: &Lyrics,
    turkish: &[String],
    now: f64,
    speed: f64,
    follow: &mut Follow,
) -> Option<f64> {
    if !lyrics.timed {
        still(ui, song, lyrics, turkish);
        return None;
    }
    let c = colors();
    let area = ui.max_rect();
    let width = area.width() - GUTTER;
    let current = lyrics.line_at(now);

    let mut y = 28.0;
    let place = |(i, line): (usize, &crate::lyrics::Line)| {
        let translated = turkish.get(i).filter(|text| !text.is_empty());
        let (main, sub) = match translated {
            Some(tr) => (tr.as_str(), Some(line.text.as_str())),
            None => (line.text.as_str(), None),
        };
        let text = wrapped(ui, main, fonts::bold(23.0), c.text, width - 24.0);
        let under = sub.map(|text| wrapped(ui, text, fonts::regular(16.0), c.text, width - 24.0));
        let top = y;
        let height = text.size().y + under.as_ref().map_or(0.0, |under| UNDER + under.size().y);
        y += height + GAP;
        (top, height, text, under)
    };
    let lines = lyrics.lines.iter().enumerate().map(place).collect::<Vec<_>>();
    // Son satır da yukarı çıkabilsin diye altta boşluk var.
    let height = y + area.height() * (1.0 - HEIGHT);

    let target = current.map_or(0.0, |i| lines[i].0 + lines[i].1 / 2.0);
    let target = (target - area.height() * HEIGHT).clamp(0.0, (height - area.height()).max(0.0));
    let following = follow.free_until.is_none_or(|until| Instant::now() >= until);
    let old = follow.at.take().filter(|(old, _)| old == song).map(|(_, at)| at);
    let mut at = old.unwrap_or(target);
    if following {
        follow.free_until = None;
        // Uzun bekleyişten sonraki ilk kare tek sıçrayışta gitmesin.
        let time = ui.input(|i| i.stable_dt).min(1.0 / 30.0);
        at += (target - at) * (1.0 - (-7.0 * time).exp());
        if (target - at).abs() < 0.5 {
            at = target;
        } else {
            ui.ctx().request_repaint();
        }
    }

    let mut scroll = ScrollArea::vertical().id_salt(("lyrics", song)).auto_shrink(false);
    if following {
        scroll = scroll.vertical_scroll_offset(at.round());
    }
    let mut clicked = None;
    let output = scroll.show(ui, |ui| {
        let (whole, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        for (i, (top, height, text, under)) in lines.iter().enumerate() {
            let min = whole.min + vec2(0.0, *top);
            let rect = Rect::from_min_size(min, vec2(width, *height)).expand2(vec2(0.0, GAP / 2.0));
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let id = ui.scope_id().with(i);
            let line = ui.interact(rect, id, Sense::click());
            let lit = ui.ctx().animate_bool_with_time(id.with("lit"), current == Some(i), 0.25);
            let dim = match current.map(|current| current.abs_diff(i)) {
                _ if line.hovered() => 200.0,
                Some(0 | 1) => 130.0,
                Some(2) => 105.0,
                _ => 80.0,
            };
            let ink = egui::lerp(dim..=255.0, lit);
            let mut at = pos2(min.x + 8.0, min.y);
            ui.painter().galley_with_override_text_color(at, text.clone(), c.over(ink as u8));
            if let Some(under) = under {
                at.y += text.size().y + UNDER;
                let color = c.over((ink * 0.8) as u8);
                ui.painter().galley_with_override_text_color(at, under.clone(), color);
            }
            if line.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                clicked = Some(lyrics.lines[i].start);
            }
        }
        let source = line(ui, &lyrics.source, fonts::regular(13.0), c.muted, width - 24.0);
        ui.painter().galley(whole.min + vec2(8.0, y + 12.0), source, c.muted);
    });

    let shown = output.state.clamped_offset().y;
    let expected = if following { at.round() } else { old.unwrap_or(shown) };
    if (shown - expected).abs() > 1.0 {
        follow.free_until = Some(Instant::now() + PATIENCE);
        at = shown;
    } else if !following {
        at = shown;
    }
    if clicked.is_some() {
        follow.free_until = None;
    }
    follow.at = Some((song.to_owned(), at));

    if let Some(until) = follow.free_until {
        ui.ctx().request_repaint_after(until.saturating_duration_since(Instant::now()));
    }
    // Sıradaki satır tam vaktinde yansın.
    let next = lyrics.lines.get(current.map_or(0, |i| i + 1)).filter(|_| speed > 0.0);
    if let Some(wait) = next.map(|next| (next.start - now) / speed).filter(|wait| *wait > 0.0) {
        ui.ctx().request_repaint_after(Duration::from_secs_f64(wait + 0.005));
    }
    clicked
}

/// Sağ altta duran "Türkçesi" düğmesi; basıldıysa `true`.
pub fn translate_button(ui: &Ui, on: bool, translation: &Lazy<Vec<String>>) -> bool {
    let c = colors();
    let about = match translation {
        Lazy::Missing(why) if on => format!("{why}\nYeniden denemek için tıkla."),
        _ if on => "Çeviriyi gizle".to_owned(),
        _ => "Sözleri Türkçe göster, orijinali altında kalsın.\nSözler çevrilmek üzere MyMemory adlı servise gönderilir."
            .to_owned(),
    };
    let loading = on && matches!(translation, Lazy::Loading);
    let name = if loading { "Çevriliyor…" } else { "Türkçesi" };
    let area = ui.max_rect();
    let text = line(ui, name, fonts::bold(13.0), c.text, 200.0);
    let size = vec2(text.size().x + 28.0, 32.0);
    let rect = Rect::from_min_size(area.max - vec2(GUTTER + size.x, 14.0 + size.y), size);
    let button = ui.interact(rect, ui.scope_id().with("translate"), Sense::click());
    // Altından sözler geçiyor; okunsun diye zemini dolu.
    let lit = on && !loading;
    let fill = if lit { c.text } else { c.raised };
    ui.painter().rect_filled(rect, CornerRadius::same(16), fill);
    let border = c.over(if button.hovered() { 90 } else { 45 });
    ui.painter().rect_stroke(rect, CornerRadius::same(16), Stroke::new(1.0, border), StrokeKind::Inside);
    let ink = if lit { c.raised } else { c.text };
    ui.painter().galley_with_override_text_color(rect.center() - text.size() / 2.0, text, ink);
    button.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(about).clicked()
}

/// Zamanı bilinmeyen sözler yalnızca okunur.
fn still(ui: &mut Ui, song: &str, lyrics: &Lyrics, turkish: &[String]) {
    ScrollArea::vertical().id_salt(song).auto_shrink(false).show(ui, |ui| {
        ui.set_max_width(ui.available_width() - GUTTER);
        ui.add_space(20.0);
        let c = colors();
        if turkish.iter().any(|text| !text.is_empty()) {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (line, tr) in lyrics.lines.iter().zip(turkish) {
                if !tr.is_empty() {
                    ui.label(RichText::new(tr).font(fonts::regular(17.0)).color(c.text));
                    ui.label(RichText::new(&line.text).font(fonts::regular(14.0)).color(c.muted));
                } else {
                    ui.label(RichText::new(&line.text).font(fonts::regular(17.0)).color(c.text));
                }
                ui.add_space(9.0);
            }
        } else {
            let text = lyrics.lines.iter().map(|line| line.text.as_str()).collect::<Vec<_>>().join("\n");
            let text = RichText::new(text).font(fonts::regular(17.0));
            ui.label(text.line_height(Some(29.0)).color(c.text));
        }
        ui.add_space(20.0);
        ui.label(RichText::new(&lyrics.source).font(fonts::regular(13.0)).color(colors().muted));
        ui.add_space(32.0);
    });
}
