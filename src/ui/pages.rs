//! Ortadaki sayfalar: raflı sayfalar (ana sayfa, keşfet, sanatçı…), listeler ve arama.

use std::time::{Duration, Instant};

use egui::{
    Align2, Color32, CornerRadius, CursorIcon, Popup, Rect, RichText, ScrollArea, Sense, Ui, pos2,
    vec2,
};

use super::widgets::*;
use super::{FEED_AHEAD, PADDING};
use crate::api::{Details, Kind, Playlist, Track};
use crate::app::{Account, Action, App, Body, LIBRARY, LIBRARY_SONGS, Page, Phase, Section, address};
use crate::feed::{Feed, Header, Items, Link, Shelf, Tag, Target, Top};
use crate::fonts;
use crate::icons;
use crate::theme::colors;

/// Bir raftaki şarkı sütununun üst üste kaç satır tuttuğu.
const COLUMN: usize = 4;

impl App {
    pub(super) fn page_view(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let Some(page) = self.pages.last() else { return };
        let mut kit = kit!(self, actions);
        let mut own_cover = false;
        match &page.body {
            Body::Feed { link, feed, chip } => {
                own_cover = feed.header.is_some();
                let photo = self.profile.as_ref().and_then(|p| p.photo.as_deref());
                let home = link.id == Section::Home.id() && chip.is_none();
                let mixes = self.mixes.as_ref().filter(|_| home);
                feed_view(ui, &mut kit, page, link, feed, *chip, photo, mixes);
            }
            Body::List { list, details, tracks, .. } => {
                own_cover = true;
                list_view(ui, &mut kit, page, list, details, tracks);
            }
            Body::Search { query, kind, feed } => {
                let signed_in = self.account == Account::SignedIn;
                search_view(ui, &mut kit, page, query, *kind, feed, signed_in);
            }
            Body::Stats(stats) => {
                super::stats::view(ui, &mut kit, page, stats, self.mixes.as_ref());
            }
        }
        let hovered = kit.hovered;
        let tint = if own_cover { kit.tint } else { kit.item_tint };
        // Sayfa kaydıkça ilk görünen kapak değişiyor; ışık onu kovalamasın.
        if self.look.page_tint.map(|(number, _)| number) != Some(page.number) {
            self.look.page_tint = tint.map(|tint| (page.number, tint));
        }
        self.watch_hover(ui, hovered, actions);
    }

    /// Fare bir şarkıda azıcık durursa tıklamayı beklemeden adresini aramaya başlarız.
    pub(super) fn watch_hover(&mut self, ui: &Ui, now: Option<String>, actions: &mut Vec<Action>) {
        const PAUSE: Duration = Duration::from_millis(70);
        // Düğmeye basmakla bırakmak arası bile ~0,1 sn; onu da değerlendir.
        let pressed = ui.input(|i| i.pointer.primary_down());
        let Some(id) = now else {
            self.look.hovered = None;
            return;
        };
        match &self.look.hovered {
            Some((old, since)) if *old == id => {
                if pressed || since.elapsed() >= PAUSE {
                    actions.push(Action::Hint(id));
                }
            }
            _ => {
                self.look.hovered = Some((id, Instant::now()));
                ui.ctx().request_repaint_after(PAUSE + Duration::from_millis(10));
            }
        }
    }
}

#[expect(clippy::too_many_arguments, reason = "sayfanın bütün parçaları")]
fn feed_view(
    ui: &mut Ui,
    kit: &mut Kit<'_>,
    page: &Page,
    link: &Link,
    feed: &Feed,
    chip: Option<usize>,
    photo: Option<&str>,
    mixes: Option<&Shelf>,
) {
    ScrollArea::vertical().id_salt(("page", page.number)).auto_shrink(false).show(ui, |ui| {
        ui.set_max_width(ui.available_width() - GUTTER);
        ui.spacing_mut().item_spacing.y = 0.0;
        if let Some(header) = &feed.header {
            artist_header(ui, kit, header, link);
        } else {
            ui.add_space(12.0);
        }
        let library = LIBRARY.iter().position(|(_, id)| *id == link.id);
        let title = match library {
            Some(_) => "Kitaplık",
            None if link.id == Section::History.id() => "Geçmiş",
            None if feed.chips.is_empty() => &feed.title,
            None => "",
        };
        if !title.is_empty() {
            ui.label(RichText::new(title).font(fonts::bold(30.0)).color(colors().text));
            ui.add_space(14.0);
        }
        if library.is_some() {
            let names = LIBRARY.iter().map(|(name, _)| *name);
            if let Some(i) = chips(ui, names, library).filter(|i| Some(*i) != library) {
                kit.actions.push(Action::Open(Target::Page(Link::new(LIBRARY[i].1))));
            }
            ui.add_space(12.0);
        } else if !feed.chips.is_empty()
            && let Some(i) = chips(ui, feed.chips.iter().map(|c| c.title.as_str()), chip)
        {
            kit.actions.push(Action::Chip(i));
        }

        kit.play_all = link.id == LIBRARY_SONGS;
        let empty = if feed.message.is_empty() { "Burada henüz bir şey yok." } else { &feed.message };
        shelves_view(ui, kit, page, feed, photo, empty, mixes);
    });
}

/// Alt alta raflar; sona yaklaşınca devamını ister ki kaydırma hiç duraklamasın.
fn shelves_view(
    ui: &mut Ui,
    kit: &mut Kit<'_>,
    page: &Page,
    feed: &Feed,
    photo: Option<&str>,
    empty: &str,
    mixes: Option<&Shelf>,
) {
    for (i, shelf) in feed.shelves.iter().enumerate() {
        ui.push_id(i, |ui| shelf_view(ui, kit, shelf, photo));
        // YouTube'un ilk rafı yerinde kalsın, kendi karışıklarımız hemen altında.
        if let Some(mixes) = mixes.filter(|_| i == 0) {
            ui.push_id("mixes", |ui| shelf_view(ui, kit, mixes, None));
        }
    }
    if let Some(error) = &page.error {
        problem(ui, kit, error);
    } else if page.loading {
        skeleton_shelves(ui, if feed.shelves.is_empty() { 2 } else { 1 });
    } else if feed.shelves.is_empty() && feed.top.is_none() {
        ui.add_space(24.0);
        ui.label(RichText::new(empty).font(fonts::regular(15.0)).color(colors().muted));
    }
    let left = ui.cursor().top() - ui.clip_rect().bottom();
    if feed.next.is_some() && !page.loading && left < FEED_AHEAD {
        kit.actions.push(Action::More);
    }
    ui.add_space(32.0);
}

fn problem(ui: &mut Ui, kit: &mut Kit<'_>, error: &str) {
    ui.add_space(24.0);
    ui.label(RichText::new(error).font(fonts::regular(15.0)).color(colors().error));
    ui.add_space(12.0);
    if primary_button(ui, "Yeniden dene") {
        kit.actions.push(Action::Reload);
    }
}

fn artist_header(ui: &mut Ui, kit: &mut Kit<'_>, header: &Header, link: &Link) {
    let c = colors();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 232.0), Sense::hover());
    let photo = Rect::from_min_size(rect.min + vec2(0.0, 20.0), vec2(180.0, 180.0));
    kit.tint = kit.picture(ui, header.thumb.as_deref(), photo, true);
    let left = photo.right() + 28.0;
    let width = rect.right() - left;
    let title = line(ui, &header.title, fonts::bold(44.0), c.text, width);
    ui.painter().galley(pos2(left, photo.top() + 14.0), title, c.text);
    let about = line(ui, &header.about, fonts::regular(14.5), c.muted, width);
    ui.painter().galley(pos2(left, photo.top() + 78.0), about, c.muted);

    let buttons = Rect::from_min_size(pos2(left, photo.bottom() - 58.0), vec2(width, 40.0));
    region(ui, "artist", buttons, |ui| {
        let mut at = pos2(left, buttons.top() + 18.0);
        if let Some(list) = &header.shuffle {
            let clicked = ui.horizontal(|ui| {
                let clicked = primary_button(ui, "Karıştır");
                at.x = ui.min_rect().right() + 10.0;
                clicked
            });
            if clicked.inner {
                kit.actions.push(Action::PlayStation(list.clone()));
            }
        }
        let mut button = |text: &str, action: &dyn Fn() -> Action| {
            let (clicked, width) = outlined(ui, at, Align2::LEFT_CENTER, text);
            at.x += width + 10.0;
            if clicked {
                kit.actions.push(action());
            }
        };
        if let Some(list) = &header.radio {
            button("Radyo", &|| Action::PlayStation(list.clone()));
        }
        if let Some(channel) = &header.channel {
            let name = if channel.subscribed { "Abonesin" } else { "Abone ol" };
            button(format!("{name}  {}", channel.count).trim_end(), &|| Action::Subscribe);
        }
        if !header.story.is_empty() {
            let title = || format!("{} hakkında", header.title);
            button("Hakkında", &|| Action::Read { title: title(), text: header.story.clone() });
        }
        let share = Rect::from_center_size(at + vec2(16.0, 0.0), vec2(34.0, 34.0));
        if small_icon(ui, "share", icons::LINK, share, "Bağlantıyı kopyala", c.text) {
            kit.actions.push(Action::CopyLink(address::of_artist(&link.id)));
        }
    });
}

/// Bir satıra kaç tane sığdığı ve satırı tam dolduran genişlik.
fn fit(width: f32, wanted: f32, gap: f32) -> (usize, f32) {
    let count = ((width + gap) / (wanted + gap)).floor().max(1.0);
    (count as usize, ((width - gap * (count - 1.0)) / count).floor())
}

pub(super) fn shelf_view(ui: &mut Ui, kit: &mut Kit<'_>, shelf: &Shelf, photo: Option<&str>) {
    let width = ui.available_width();
    let count = shelf.items.len();
    // Her türün kutu boyu, satır sayısı ve aralığı.
    let (columns, size, rows, gap) = match &shelf.items {
        Items::Cards(_) => {
            let (columns, side) = fit(width, 168.0, GAP);
            (columns, vec2(side, side + CARD_TEXT), 1, GAP)
        }
        Items::Tracks(_) if shelf.sideways => {
            let (columns, side) = fit(width, 320.0, 16.0);
            (columns, vec2(side, ROW), COLUMN, 16.0)
        }
        Items::Tracks(_) => (1, vec2(width, ROW), 1, 0.0),
        Items::Tags(_) => {
            let (columns, side) = fit(width, 190.0, 12.0);
            (columns, vec2(side, 60.0), COLUMN, 12.0)
        }
    };
    let total_columns = if shelf.sideways { count.div_ceil(rows) } else { columns };
    let step = size.x + gap;
    let end = (total_columns as f32 * step - gap - width).max(0.0);
    let id = ui.scope_id().with("strip");
    shelf_title(ui, kit, shelf, photo, (id, end, columns as f32 * step));

    let lines = if shelf.sideways { rows.min(count) } else { count.div_ceil(columns) };
    let line_gap = if matches!(shelf.items, Items::Cards(_)) && !shelf.sideways { 12.0 } else { 0.0 };
    let height = lines as f32 * (size.y + line_gap) - line_gap;
    let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    if !ui.is_rect_visible(area) {
        return;
    }
    let offset = if end > 0.0 { strip_offset(ui, id, area, end) } else { 0.0 };
    region(ui, "items", area, |ui| {
        for i in 0..count {
            let (column, line) =
                if shelf.sideways { (i / rows, i % rows) } else { (i % columns, i / columns) };
            let at = vec2(column as f32 * step - offset, line as f32 * (size.y + line_gap));
            let rect = Rect::from_min_size(area.min + at, size);
            if !ui.is_rect_visible(rect) {
                continue;
            }
            match &shelf.items {
                Items::Cards(cards) => card(ui, kit, &cards[i], rect, i),
                Items::Tags(tags) => tag(ui, kit, &tags[i], rect.shrink2(vec2(0.0, 6.0))),
                Items::Tracks(tracks) => {
                    if track_row(ui, kit, rect, &tracks[i], Row { order: i, ..Row::default() }) {
                        kit.actions.push(if kit.play_all {
                            Action::PlayAll(tracks.clone(), i)
                        } else {
                            Action::Play(tracks[i].clone())
                        });
                    }
                }
            }
        }
    });
}

/// Rafın başlığı; sağında "Daha fazla" ve kaydırma okları.
fn shelf_title(
    ui: &mut Ui,
    kit: &mut Kit<'_>,
    shelf: &Shelf,
    photo: Option<&str>,
    (strip, end, step): (egui::Id, f32, f32),
) {
    let c = colors();
    if shelf.title.is_empty() {
        ui.add_space(8.0);
        return;
    }
    let strapline = !shelf.strapline.is_empty();
    let height = if strapline { 100.0 } else { 86.0 };
    let target = shelf.link.as_ref().or(shelf.more.as_ref());
    let sense = if target.is_some() { Sense::click() } else { Sense::hover() };
    let (rect, ground) = ui.allocate_exact_size(vec2(ui.available_width(), height), sense);
    let bottom = rect.bottom() - 16.0;
    let mut left = rect.left();
    if let Some(photo) = photo.filter(|_| strapline) {
        let circle = Rect::from_min_size(pos2(left, bottom - 50.0), vec2(48.0, 48.0));
        kit.picture(ui, Some(photo), circle, true);
        left = circle.right() + 16.0;
    }
    let mut right = pos2(rect.right(), bottom - 18.0);
    if end > 0.0 {
        strip_arrows(ui, strip, right, end, step);
        right.x -= 90.0;
    }
    if let Some(more) = &shelf.more {
        let (clicked, width) = outlined(ui, right, Align2::RIGHT_CENTER, "Daha fazla");
        if clicked {
            kit.actions.push(Action::Open(more.clone()));
        }
        right.x -= width + 12.0;
    }
    let width = right.x - left;
    let title = line(ui, &shelf.title, fonts::bold(26.0), c.text, width);
    let at = pos2(left, bottom - title.size().y);
    let spot = || target.map(|target| (0..shelf.title.len(), Action::Open(target.clone())));
    linked_line(ui, kit.actions, &ground, at, title, c.text, || spot().into_iter().collect());
    if strapline {
        let text = line(ui, &shelf.strapline, fonts::regular(13.5), c.muted, width);
        ui.painter().galley(pos2(left, bottom - 54.0), text, c.muted);
    }
}

/// Ruh hâli düğmesi: solunda kendi renginden bir çizgi.
fn tag(ui: &Ui, kit: &mut Kit<'_>, tag: &Tag, rect: Rect) {
    let c = colors();
    let button = ui.interact(rect, ui.scope_id().with(("tag", &tag.title)), Sense::click());
    let round = CornerRadius::same(6);
    ui.painter().rect_filled(rect, round, c.over(if button.hovered() { 44 } else { 26 }));
    if let Some([r, g, b]) = tag.color {
        let stripe = Rect::from_min_size(rect.min, vec2(6.0, rect.height()));
        let round = CornerRadius { nw: 6, sw: 6, ne: 0, se: 0 };
        ui.painter().rect_filled(stripe, round, Color32::from_rgb(r, g, b));
    }
    let text = line(ui, &tag.title, fonts::bold(14.0), c.text, rect.width() - 30.0);
    let at = pos2(rect.left() + 18.0, rect.center().y - text.size().y / 2.0);
    ui.painter().galley(at, text, c.text);
    if button.clicked() {
        kit.actions.push(Action::Open(Target::Page(tag.link.clone())));
    }
}

fn skeleton_shelves(ui: &mut Ui, count: usize) {
    let (columns, side) = fit(ui.available_width(), 168.0, GAP);
    for shelf in 0..count {
        let size = vec2(ui.available_width(), side + CARD_TEXT + 90.0);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let title = Rect::from_min_size(rect.min + vec2(0.0, 40.0), vec2(260.0, 26.0));
        skeleton(ui, title, 6, shelf);
        for i in 0..columns {
            let left = rect.left() + i as f32 * (side + GAP);
            let cover = Rect::from_min_size(pos2(left, rect.top() + 90.0), vec2(side, side));
            skeleton(ui, cover, 6, i + shelf);
            let text = Rect::from_min_size(cover.left_bottom() + vec2(0.0, 14.0), vec2(side * 0.7, 12.0));
            skeleton(ui, text, 5, i + shelf);
        }
    }
}

fn list_view(
    ui: &mut Ui,
    kit: &mut Kit<'_>,
    page: &Page,
    list: &Playlist,
    details: &Details,
    tracks: &[Track],
) {
    let area = ui.max_rect();
    // Geniş pencerede kapak solda sabit durur, şarkılar sağda akar.
    let rows_area = if area.width() >= 700.0 {
        let (left, right) = area.split_left_right_at_x(area.left() + 272.0);
        region(ui, "header", left, |ui| tall_header(ui, kit, page, list, details, tracks));
        Rect::from_min_max(right.min + vec2(PADDING, 12.0), right.max)
    } else {
        let (top, rest) = area.split_top_bottom_at_y(area.top() + 160.0);
        region(ui, "header", top, |ui| flat_header(ui, kit, page, list, details, tracks));
        rest
    };
    region(ui, "tracks", rows_area, |ui| {
        if let Some(error) = &page.error {
            return problem(ui, kit, error);
        }
        if tracks.is_empty() {
            if page.loading {
                skeleton_rows(ui, 8);
            } else {
                let text = RichText::new("Bu listede çalınabilecek şarkı yok.");
                ui.label(text.font(fonts::regular(15.0)).color(colors().muted));
            }
            return;
        }
        let own = details.own.is_some();
        let place = if own { Place::OwnList } else { Place::Elsewhere };
        // Hepsi gelmeden taşınırsa yolda olan satırlar yanlış yere eklenir.
        let movable = own && !page.loading;
        let id = ("tracks", page.number);
        let moved = rows(ui, id, None, tracks, movable, |ui, rect, i, track| {
            let options = Row { order: i, numbered: list.is_album(), place };
            if track_row(ui, kit, rect, track, options) {
                // Başka yerden çalıyor olsa da satırdaki "duraklat" onu duraklatmalı.
                let same = kit.playing == Some(&track.id) && matches!(kit.phase, Phase::Playing | Phase::Paused);
                let play = Action::PlayPage { index: i, shuffle: false };
                kit.actions.push(if same { Action::Toggle } else { play });
            }
        });
        if let Some((from, to)) = moved {
            kit.actions.push(Action::MoveInPage { from, to });
        }
    });
}

fn tall_header(
    ui: &mut Ui,
    kit: &mut Kit<'_>,
    page: &Page,
    list: &Playlist,
    details: &Details,
    tracks: &[Track],
) {
    let c = colors();
    let area = ui.max_rect();
    // Alçak pencerede kapak küçülür ki düğmeler görünür kalsın.
    let side = (area.height() - 290.0).clamp(120.0, 264.0);
    let cover = Rect::from_center_size(
        pos2(area.center().x, area.top() + 12.0 + side / 2.0),
        vec2(side, side),
    );
    kit.tint = kit.cover(ui, list.thumb.as_deref(), cover);
    let mut y = cover.bottom() + 20.0;
    let mut place = |text: &egui::Galley, gap: f32| {
        let at = pos2(area.center().x - text.size().x / 2.0, y);
        y += text.size().y + gap;
        at
    };
    let title = &list.title;
    // Uzun adlar iki satıra bölünmesin diye küçülür.
    let size = if title.chars().count() > 34 { 19.0 } else { 24.0 };
    let title = wrapped(ui, title, fonts::bold(size), c.text, area.width());
    ui.painter().galley(place(&title, 8.0), title, c.text);
    for (i, part) in list.subtitle.lines().take(3).enumerate() {
        let text = line(ui, part, fonts::regular(13.5), c.muted, area.width());
        named_line(ui, kit.actions, i, place(&text, 3.0), text, &list.names);
    }
    // Kendi sayfası yüklenince sayıyı ve süreyi YouTube zaten yazıyor.
    if list.subtitle.lines().count() < 2 {
        let text = summary(page, list, tracks);
        let text = line(ui, &text, fonts::regular(13.5), c.muted, area.width());
        ui.painter().galley(place(&text, 0.0), text, c.muted);
    }
    let center = pos2(area.center().x, y + 46.0);
    list_buttons(ui, kit, [-111.0, -60.0, 0.0, 60.0, 111.0].map(|x| center + vec2(x, 0.0)), list, details, tracks);
}

/// Listenin düğmeleri, soldan sağa: kitaplık (ya da düzenle), karıştır, çal, radyo, menü.
fn list_buttons(
    ui: &Ui,
    kit: &mut Kit<'_>,
    places: [egui::Pos2; 5],
    list: &Playlist,
    details: &Details,
    tracks: &[Track],
) {
    let [save, shuffle, play, radio, more] = places;
    let own = details.own.is_some();
    if own {
        if round_button(ui, "edit", save, 40.0, icons::EDIT, "Listeyi düzenle").clicked() {
            kit.actions.push(Action::EditList);
        }
    } else if let Some(saved) = details.saved {
        let (icon, hint) = if saved {
            (icons::CHECK, "Kitaplıktan kaldır")
        } else {
            (icons::ADD, "Kitaplığa ekle")
        };
        if round_button(ui, "save", save, 40.0, icon, hint).clicked() {
            kit.actions.push(Action::SaveList);
        }
    }
    let playlist = details.playlist.as_deref();
    if let Some(first) = tracks.first() {
        if round_button(ui, "shuffle", shuffle, 44.0, icons::SHUFFLE, "Karıştır").clicked() {
            kit.actions.push(Action::PlayPage { index: 0, shuffle: true });
        }
        if big_play(ui, play) {
            kit.actions.push(Action::PlayPage { index: 0, shuffle: false });
        }
        if round_button(ui, "radio", radio, 44.0, icons::RADIO, "Radyo başlat").clicked() {
            let radio = list_radio(list, playlist).map(Action::PlayStation);
            kit.actions.push(radio.unwrap_or_else(|| Action::Radio(first.clone())));
        }
    }
    let more = round_button(ui, "more", more, 40.0, icons::MORE, "Diğer işlemler");
    Popup::menu(&more).show(|ui| {
        list_menu(ui, list, playlist, kit.actions);
        if own {
            if menu_item(ui, icons::EDIT, "Listeyi düzenle") {
                kit.actions.push(Action::EditList);
            }
            if menu_item(ui, icons::DELETE, "Listeyi sil") {
                kit.actions.push(Action::AskDelete);
            }
        }
    });
}

fn flat_header(
    ui: &mut Ui,
    kit: &mut Kit<'_>,
    page: &Page,
    list: &Playlist,
    details: &Details,
    tracks: &[Track],
) {
    let c = colors();
    let area = ui.max_rect();
    let cover = Rect::from_min_size(area.min + vec2(0.0, 12.0), vec2(132.0, 132.0));
    kit.tint = kit.cover(ui, list.thumb.as_deref(), cover);
    let left = cover.right() + 22.0;
    let width = area.right() - left;
    let title = line(ui, &list.title, fonts::bold(28.0), c.text, width);
    ui.painter().galley(pos2(left, cover.top()), title, c.text);
    // Tek satır yer var: sanatçısı ve ne kadar sürdüğü.
    let mut about = summary(page, list, tracks);
    if let Some(first) = list.subtitle.lines().next().filter(|_| !list.names.is_empty()) {
        about = format!("{first} • {about}");
    }
    let about = line(ui, &about, fonts::regular(14.0), c.muted, width);
    named_line(ui, kit.actions, 0, pos2(left, cover.top() + 42.0), about, &list.names);
    let first = pos2(left + 28.0, cover.bottom() - 28.0);
    let places = [168.0, 60.0, 0.0, 114.0, 219.0].map(|x| first + vec2(x, 0.0));
    list_buttons(ui, kit, places, list, details, tracks);
}

fn big_play(ui: &Ui, center: egui::Pos2) -> bool {
    let c = colors();
    let rect = Rect::from_center_size(center, vec2(56.0, 56.0));
    let button = ui.interact(rect, ui.scope_id().with("play"), Sense::click());
    ui.painter().circle_filled(center, if button.hovered() { 29.0 } else { 28.0 }, c.text);
    icons::paint(ui, icons::PLAY, center, 32.0, c.inverse());
    button.on_hover_text("Çal").clicked()
}

/// "128 şarkı · 8 sa 12 dk"
fn summary(page: &Page, list: &Playlist, tracks: &[Track]) -> String {
    let count = tracks.len();
    let what = if list.id.starts_with("MPSP") { "bölüm" } else { "şarkı" };
    if page.loading {
        return if count == 0 { "Yükleniyor…".into() } else { format!("{count}+ {what}") };
    }
    let minutes = tracks.iter().filter_map(|t| t.seconds).sum::<u32>() / 60;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{count} {what} · {minutes} dk"),
        (hours, minutes) => format!("{count} {what} · {hours} sa {minutes} dk"),
    }
}

fn search_view(
    ui: &mut Ui,
    kit: &mut Kit<'_>,
    page: &Page,
    query: &str,
    kind: Kind,
    feed: &Feed,
    signed_in: bool,
) {
    ui.add_space(12.0);
    let kinds = Kind::ALL.into_iter().filter(|(kind, _)| signed_in || *kind != Kind::Library);
    let kinds = kinds.collect::<Vec<_>>();
    let selected = kinds.iter().position(|(k, _)| *k == kind);
    if let Some(i) = chips(ui, kinds.iter().map(|(_, name)| *name), selected) {
        kit.actions.push(Action::SearchKind(kinds[i].0));
    }
    ui.add_space(14.0);
    let id = ("results", page.number);
    // Tek tür şarkı aranıyorsa sonuçlar uzun, düz bir liste.
    if let ([Shelf { items: Items::Tracks(tracks), .. }], None) = (&feed.shelves[..], &feed.top) {
        rows(ui, id, None, tracks, false, |ui, rect, order, track| {
            if track_row(ui, kit, rect, track, Row { order, ..Row::default() }) {
                kit.actions.push(Action::Play(track.clone()));
            }
            if order + 20 > tracks.len() && feed.next.is_some() && !page.loading {
                kit.actions.push(Action::More);
            }
        });
        return;
    }
    if page.loading && feed.shelves.is_empty() && page.error.is_none() {
        return skeleton_rows(ui, 9);
    }
    ScrollArea::vertical().id_salt(id).auto_shrink(false).show(ui, |ui| {
        ui.set_max_width(ui.available_width() - GUTTER);
        ui.spacing_mut().item_spacing.y = 0.0;
        if let Some(top) = &feed.top {
            top_view(ui, kit, top);
        }
        shelves_view(ui, kit, page, feed, None, &format!("“{query}” için sonuç yok."), None);
    });
}

/// Aramanın en iyi sonucu: solda büyük kutu, sığıyorsa sağında birkaç şarkısı.
pub(super) fn top_view(ui: &mut Ui, kit: &mut Kit<'_>, top: &Top) {
    let c = colors();
    let width = ui.available_width();
    let songs = if width >= 760.0 { top.tracks.len().min(3) } else { 0 };
    let (area, _) = ui.allocate_exact_size(vec2(width, 184.0), Sense::hover());
    let ratio = if songs > 0 { 0.46 } else { 1.0 };
    let rect = Rect::from_min_size(area.min, vec2((width * ratio).round(), area.height()));
    let ground = ui.interact(rect, ui.scope_id().with("top"), Sense::click());
    let fill = c.over(if ground.contains_pointer() { 30 } else { 18 });
    ui.painter().rect_filled(rect, CornerRadius::same(12), fill);

    let round = top.card.is_artist();
    let cover = Rect::from_min_size(rect.min + vec2(20.0, 20.0), vec2(144.0, 144.0));
    kit.item_tint = kit.picture(ui, top.card.thumb.as_deref(), cover, round);
    let left = cover.right() + 22.0;
    let width = rect.right() - left - 16.0;
    let title = line(ui, &top.card.title, fonts::bold(25.0), c.text, width);
    let spots = || match &top.card.target {
        Target::Song(_) => Vec::new(),
        target => vec![(0..top.card.title.len(), Action::Open(target.clone()))],
    };
    let at = pos2(left, cover.top() + 14.0);
    let mut on_name = linked_line(ui, kit.actions, &ground, at, title, c.text, spots);
    let about = line(ui, &top.card.subtitle, fonts::regular(14.0), c.muted, width);
    let spots = || name_spots(&top.card.subtitle, &top.card.names);
    let at = pos2(left, cover.top() + 52.0);
    on_name |= linked_line(ui, kit.actions, &ground, at, about, c.muted, spots);

    let play = match (&top.card.target, &top.shuffle) {
        (Target::Song(track), _) => {
            if ground.contains_pointer() {
                kit.hovered = Some(track.id.clone());
            }
            Some(("Çal", Action::Play(track.clone())))
        }
        (Target::List(list), _) => {
            Some(("Çal", Action::PlayList { list: list.clone(), shuffle: false }))
        }
        (_, Some(list)) => Some(("Karıştır", Action::PlayStation(list.clone()))),
        _ => None,
    };
    let mut pressed = false;
    if let Some((name, action)) = play {
        let button = Rect::from_min_size(pos2(left, cover.bottom() - 46.0), vec2(width, 40.0));
        pressed = region(ui, "top play", button, |ui| primary_button(ui, name));
        if pressed && first_press(ui, ui.scope_id().with("top press")) {
            kit.actions.push(action);
        }
    }
    match &top.card.target {
        Target::Song(track) => {
            if ground.double_clicked() && !pressed && !on_name {
                kit.actions.push(Action::Play(track.clone()));
            }
        }
        target => {
            if ground.on_hover_cursor(CursorIcon::PointingHand).clicked() && !pressed && !on_name {
                kit.actions.push(Action::Open(target.clone()));
            }
        }
    }
    for (i, track) in top.tracks.iter().take(songs).enumerate() {
        let min = pos2(rect.right() + 20.0, area.top() + 8.0 + i as f32 * ROW);
        let row = Rect::from_min_size(min, vec2(area.right() - min.x, ROW));
        // Aşağıdaki "Şarkılar" rafındakilerle karışmasınlar.
        if track_row(ui, kit, row, track, Row { order: 1000 + i, ..Row::default() }) {
            kit.actions.push(Action::Play(track.clone()));
        }
    }
}
