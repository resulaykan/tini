//! İstatistik sayfası: özet kutuları, süre çubukları, en çok dinlenenler.

use egui::{
    Align2, CornerRadius, CursorIcon, Popup, Rect, RichText, ScrollArea, Sense, Stroke, Ui, pos2,
    vec2,
};

use super::pages::shelf_view;
use super::widgets::*;
use crate::app::{Action, Page, StatsPage};
use crate::feed::{Link, Shelf, Target};
use crate::fonts;
use crate::stats::{Period, Ranked, Report};
use crate::theme::colors;

/// İki liste bu genişlikten sonra yan yana durur.
const WIDE: f32 = 720.0;

pub fn view(ui: &mut Ui, kit: &mut Kit<'_>, page: &Page, stats: &StatsPage, mixes: Option<&Shelf>) {
    let c = colors();
    ScrollArea::vertical().id_salt(("page", page.number)).auto_shrink(false).show(ui, |ui| {
        ui.set_max_width(ui.available_width() - GUTTER);
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(12.0);
        let title = "Dinleme istatistikleri";
        ui.label(RichText::new(title).font(fonts::bold(30.0)).color(c.text));
        ui.add_space(14.0);
        let Some(report) = &stats.report else { return };
        let now = stats.periods.iter().position(|(period, _)| *period == stats.period);
        if let Some(i) = chips(ui, stats.periods.iter().map(|(_, name)| name.as_str()), now) {
            kit.actions.push(Action::Period(stats.periods[i].0));
        }
        ui.add_space(22.0);
        if report.plays == 0 {
            let text = "Bu dönemde dinlediğin bir şey yok. Şarkı dinledikçe burası dolacak.";
            ui.label(RichText::new(text).font(fonts::regular(15.0)).color(c.muted));
        } else {
            tiles(ui, report);
            ui.add_space(30.0);
            chart(ui, report, stats.period);
            ui.add_space(30.0);
            lists(ui, kit, report);
        }
        if let Some(mixes) = mixes {
            shelf_view(ui, kit, mixes, None);
        } else if report.plays > 0 {
            ui.add_space(20.0);
            let text = "Birkaç şarkı daha dinleyince sana özel karışıklar da burada belirecek.";
            ui.label(RichText::new(text).font(fonts::regular(14.0)).color(c.muted));
        }
        ui.add_space(26.0);
        let (foot, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
        let clear = outlined(ui, foot.right_center(), Align2::RIGHT_CENTER, "İstatistikleri sil");
        if clear.0 {
            kit.actions.push(Action::AskClearStats);
        }
        let text = "Bunlar yalnızca bu bilgisayarda durur. En az yarım dakika dinlediğin şarkılar sayılır.";
        let text = line(ui, text, fonts::regular(13.0), c.muted, foot.width() - clear.1 - 20.0);
        ui.painter().galley(foot.left_center() - vec2(0.0, text.size().y / 2.0), text, c.muted);
        ui.add_space(32.0);
    });
}

fn tiles(ui: &mut Ui, report: &Report) {
    const GAP: f32 = 12.0;
    let c = colors();
    let tiles = [
        ("Toplam süre", duration(report.seconds)),
        ("Çalma", report.plays.to_string()),
        ("Farklı şarkı", report.songs.to_string()),
        ("Sanatçı", report.artists.to_string()),
    ];
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 84.0), Sense::hover());
    let width = (row.width() - GAP * 3.0) / 4.0;
    for (i, (name, value)) in tiles.into_iter().enumerate() {
        let min = row.min + vec2(i as f32 * (width + GAP), 0.0);
        let rect = Rect::from_min_size(min, vec2(width, row.height()));
        ui.painter().rect_filled(rect, CornerRadius::same(10), c.over(16));
        let name = line(ui, name, fonts::regular(13.0), c.muted, width - 32.0);
        ui.painter().galley(rect.min + vec2(16.0, 13.0), name, c.muted);
        let value = line(ui, &value, fonts::bold(25.0), c.text, width - 28.0);
        ui.painter().galley(rect.min + vec2(16.0, 34.0), value, c.text);
    }
}

/// Günlere ya da aylara göre dinlenen süre.
fn chart(ui: &mut Ui, report: &Report, period: Period) {
    let c = colors();
    let title = match period {
        Period::Days(_) => "Günlere göre",
        _ if report.bars.len() != 12 => "Yıllara göre",
        _ => "Aylara göre",
    };
    ui.label(RichText::new(title).font(fonts::bold(18.0)).color(c.text));
    ui.add_space(12.0);
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 176.0), Sense::hover());
    let plot = Rect::from_min_max(area.min + vec2(52.0, 8.0), area.max - vec2(0.0, 24.0));
    let most = report.bars.iter().map(|bar| bar.seconds).max().unwrap_or(0);
    let step = grid_step(most);
    let top = most.div_ceil(step).max(1) * step;
    let y = |seconds: u64| plot.bottom() - plot.height() * (seconds as f32 / top as f32);
    for seconds in (0..=top).step_by(step as usize) {
        let at = y(seconds).round() + 0.5;
        let strength = if seconds == 0 { 60 } else { 22 };
        ui.painter().hline(plot.x_range(), at, Stroke::new(1.0, c.over(strength)));
        if seconds > 0 {
            let (text, font) = (duration(seconds), fonts::regular(12.0));
            ui.painter().text(pos2(plot.left() - 10.0, at), Align2::RIGHT_CENTER, text, font, c.muted);
        }
    }

    let column = plot.width() / report.bars.len() as f32;
    let width = (column * 0.62).min(36.0).round();
    // Yazılar üst üste binmesin; sığmıyorsa birkaç günde bir yaz.
    let every = (56.0 / column).ceil().max(1.0) as usize;
    let last = report.bars.len() - 1;
    for (i, bar) in report.bars.iter().enumerate() {
        let left = plot.left() + column * i as f32;
        let whole = Rect::from_min_max(pos2(left, plot.top()), pos2(left + column, area.bottom()));
        let hover = ui.interact(whole, ui.scope_id().with(("bar", i)), Sense::hover());
        if hover.hovered() {
            let ground = Rect::from_min_max(whole.min, pos2(whole.right(), plot.bottom()));
            ui.painter().rect_filled(ground, CornerRadius::same(4), c.over(18));
        }
        if bar.seconds > 0 {
            let height = (plot.bottom() - y(bar.seconds)).max(2.0);
            let center = pos2(whole.center().x, plot.bottom() - height / 2.0);
            let rect = Rect::from_center_size(center, vec2(width, height));
            let radius = (width / 2.0).min(height).min(4.0) as u8;
            let round = CornerRadius { nw: radius, ne: radius, sw: 0, se: 0 };
            ui.painter().rect_filled(rect, round, c.accent);
        }
        if (last - i).is_multiple_of(every) {
            let at = pos2(whole.center().x, area.bottom() - 9.0);
            let font = fonts::regular(12.0);
            ui.painter().text(at, Align2::CENTER_CENTER, &bar.label, font, c.muted);
        }
        hover.on_hover_text(format!("{}: {}", bar.name, duration(bar.seconds)));
    }
}

/// Çizgilerin arası: en uzun çubuğa en çok üç çizgi düşsün, yazıları yuvarlak olsun.
fn grid_step(most: u64) -> u64 {
    const MINUTES: [u64; 13] = [1, 5, 10, 15, 30, 60, 120, 300, 600, 1500, 3000, 6000, 15_000];
    let step = MINUTES.into_iter().find(|minutes| most <= minutes * 60 * 3);
    step.unwrap_or(30_000) * 60
}

fn lists(ui: &mut Ui, kit: &mut Kit<'_>, report: &Report) {
    const GAP: f32 = 28.0;
    let area = ui.available_rect_before_wrap();
    let both = area.width() > WIDE;
    let width = if both { (area.width() - GAP) / 2.0 } else { area.width() };
    let height = |rows: usize| 40.0 + rows as f32 * ROW;
    let (songs, artists) = (height(report.top_songs.len()), height(report.top_artists.len()));
    let first = Rect::from_min_size(area.min, vec2(width, songs));
    let moved = if both { vec2(width + GAP, 0.0) } else { vec2(0.0, songs + GAP) };
    let second = Rect::from_min_size(area.min + moved, vec2(width, artists));
    ranking(ui, kit, "En çok dinlediğin şarkılar", first, &report.top_songs, false);
    ranking(ui, kit, "En çok dinlediğin sanatçılar", second, &report.top_artists, true);
    ui.allocate_exact_size(vec2(area.width(), first.union(second).height()), Sense::hover());
}

fn ranking(ui: &mut Ui, kit: &mut Kit<'_>, title: &str, area: Rect, list: &[Ranked], artists: bool) {
    let c = colors();
    let text = line(ui, title, fonts::bold(18.0), c.text, area.width());
    ui.painter().galley(area.min, text, c.text);
    for (i, ranked) in list.iter().enumerate() {
        let min = area.min + vec2(0.0, 40.0 + i as f32 * ROW);
        let rect = Rect::from_min_size(min, vec2(area.width(), ROW));
        if !ui.is_rect_visible(rect) {
            continue;
        }
        let row = ui.interact(rect, ui.scope_id().with((title, i)), Sense::click());
        hover_ground(ui, rect.shrink2(vec2(0.0, 1.0)), &row, false, 6);
        let at = pos2(rect.left() + 16.0, rect.center().y);
        let number = (i + 1).to_string();
        ui.painter().text(at, Align2::CENTER_CENTER, number, fonts::bold(14.0), c.muted);
        let cover = pos2(rect.left() + 56.0, rect.center().y);
        let cover = Rect::from_center_size(cover, vec2(40.0, 40.0));
        kit.picture(ui, ranked.track.thumb.as_deref(), cover, artists);
        let times = format!("{} kez", ranked.plays);
        let (main, below) =
            if artists { (duration(ranked.seconds), times) } else { (times, duration(ranked.seconds)) };
        let right = rect.right() - 12.0;
        let main = line(ui, &main, fonts::bold(13.5), c.text, 110.0);
        let below = line(ui, &below, fonts::regular(12.5), c.muted, 110.0);
        let taken = main.size().x.max(below.size().x);
        ui.painter().galley(pos2(right - main.size().x, rect.center().y - 19.0), main, c.text);
        ui.painter().galley(pos2(right - below.size().x, rect.center().y + 2.0), below, c.muted);

        let left = cover.right() + 14.0;
        let width = right - taken - 14.0 - left;
        let name = line(ui, &ranked.name, fonts::bold(14.5), c.text, width);
        let track = &ranked.track;
        let about = if artists { format!("En çok: {}", track.title) } else { track.artist.clone() };
        ui.painter().galley(pos2(left, rect.center().y - 19.0), name, c.text);
        let about = line(ui, &about, fonts::regular(13.5), c.muted, width);
        let spots = || match artists {
            true => Vec::new(),
            false => name_spots(&track.artist, &track.credits()),
        };
        let at = pos2(left, rect.center().y + 1.0);
        let on_name = linked_line(ui, kit.actions, &row, at, about, c.muted, spots);
        if !artists {
            if row.contains_pointer() {
                kit.hovered = Some(track.id.clone());
            }
            Popup::context_menu(&row).show(|ui| track_menu(ui, track, Row::default(), kit.actions));
        }
        if row.on_hover_cursor(CursorIcon::PointingHand).clicked() && !on_name {
            kit.actions.push(match (&track.artist_id, artists) {
                (_, false) => Action::Play(track.clone()),
                (Some(id), true) => Action::Open(Target::Page(Link::new(id))),
                (None, true) => Action::SearchFor(ranked.name.clone()),
            });
        }
    }
}

/// "3 sa 20 dk" gibi.
pub fn duration(seconds: u64) -> String {
    let minutes = (seconds + 30) / 60;
    match (minutes / 60, minutes % 60) {
        _ if seconds < 60 => format!("{seconds} sn"),
        (0, minutes) => format!("{minutes} dk"),
        (hours, 0) => format!("{hours} sa"),
        (hours, minutes) => format!("{hours} sa {minutes} dk"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_well() {
        let said = [0, 59, 60, 3590, 3600, 12_000, 360_000].map(duration);
        assert_eq!(said, ["0 sn", "59 sn", "1 dk", "1 sa", "1 sa", "3 sa 20 dk", "100 sa"]);
    }

    #[test]
    fn grid_has_few_round_lines() {
        for most in [0, 40, 700, 3700, 9000, 80_000, 4_000_000] {
            let step = grid_step(most);
            assert!(most.div_ceil(step) <= 3 && step.is_multiple_of(60), "{most}: {step}");
        }
    }
}
