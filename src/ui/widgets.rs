//! Sayfaların ortak parçaları: kapak, satır, kart, düğme, menü…

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use egui::emath::GuiRounding;
use egui::text::CCursor;
use egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Galley, Id, Popup, Pos2, Rect, Response,
    RichText, ScrollArea, Sense, Spinner, Stroke, StrokeKind, TextStyle, TextWrapMode, Ui,
    UiBuilder, WidgetText, pos2, vec2,
};

use crate::alarm::Wake;
use crate::api::{Addition, Name, Origin, Playlist, Rating, Track, bare};
use crate::app::{Action, Lazy, Phase, address};
use crate::covers::{self, Covers};
use crate::feed::{Card, Link, Target};
use crate::fonts;
use crate::icons::{self, Icon};
use crate::mixes;
use crate::theme::colors;

pub const ROW: f32 = 56.0;
pub const GAP: f32 = 24.0;
/// Kayan alanların sağında kaydırma çubuğuna kalan yer.
pub const GUTTER: f32 = 20.0;
/// Kartın kapağının altında kalan yazı bölümü.
pub const CARD_TEXT: f32 = 58.0;
/// Yazının yanındaki simge bu kadar aşağı iner: harflerin ortası satırın ortasından alçakta.
pub const BESIDE: f32 = 1.0;

/// Çizim boyunca elden ele dolaşan şeyler.
pub struct Kit<'a> {
    pub covers: &'a mut Covers,
    pub actions: &'a mut Vec<Action>,
    pub playing: Option<&'a str>,
    pub phase: &'a Phase,
    /// Bu karede farenin üstünde durduğu şarkı.
    pub hovered: Option<String>,
    /// Sayfanın kendi kapağının rengi; üstteki ışık bunu alır.
    pub tint: Option<Color32>,
    /// Sayfadaki ilk kutunun ya da satırın rengi; sayfanın kendi kapağı yoksa kullanılır.
    pub item_tint: Option<Color32>,
    /// Bir şarkıya basınca benzerleri yerine rafın tamamı mı çalsın?
    pub play_all: bool,
}

impl Kit<'_> {
    pub fn state(&self, id: &str) -> RowState {
        match (self.playing == Some(id), self.phase) {
            (false, _) => RowState::Idle,
            (true, Phase::Playing) => RowState::Playing,
            (true, _) => RowState::Current,
        }
    }

    /// Kapağı çizer (gelene kadar yerini tutar), rengini döner.
    pub fn cover(&mut self, ui: &Ui, thumb: Option<&str>, rect: Rect) -> Option<Color32> {
        self.picture(ui, thumb, rect, false)
    }

    pub fn picture(
        &mut self,
        ui: &Ui,
        thumb: Option<&str>,
        rect: Rect,
        circle: bool,
    ) -> Option<Color32> {
        let scale = ui.pixels_per_point();
        let rect = rect.round_to_pixels(scale);
        let pixels = (rect.width() * scale).round() as u32;
        let cover = thumb.and_then(|url| self.covers.get(url, pixels, circle));
        let id = Id::NULL.with((thumb, pixels));
        // Diskten hemen geldiyse belirmesini izletme; sayfa olduğu gibi açılsın.
        let time = if cover.is_some_and(|cover| cover.quick) { 0.0 } else { 0.16 };
        let shown = ui.ctx().animate_bool_with_time(id, cover.is_some(), time);
        if shown < 1.0 {
            ui.painter().rect_filled(rect, corner(rect, circle), colors().over(18));
            if thumb.is_none() {
                let size = (rect.width() * 0.42).round().min(96.0);
                icons::paint(ui, icons::MUSIC, rect.center(), size, colors().over(70));
            }
        }
        let cover = cover?;
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        ui.painter().image(cover.texture.id(), rect, whole, Color32::WHITE.gamma_multiply(shown));
        Some(cover.tint)
    }
}

fn corner(rect: Rect, circle: bool) -> CornerRadius {
    CornerRadius::same(if circle { rect.width() / 2.0 } else { covers::radius(rect.width()) } as u8)
}

/// Verilen dikdörtgenin içine, dışına taşmadan çizer. Çağıranın imleci yerinden oynamaz.
pub fn region<R>(ui: &mut Ui, name: impl egui::AsIdSalt, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
    let mut inside = ui.new_child(UiBuilder::new().id_salt(name).max_rect(rect));
    inside.shrink_clip_rect(rect);
    add(&mut inside)
}

/// Yazının basılabilen bölümü ve basılınca yapılacak iş.
pub type Spot = (Range<usize>, Action);

/// Tek satırlık yazıyı çizer. Fare içindeki basılabilen bir adın üstündeyse onu aydınlatır,
/// basılınca işini ekler ve `true` döner; zemin o tıklamayı kendine saymasın.
///
/// Adlar ayrı birer düğme değil, tıklamalar zeminden (`ground`) okunuyor. Yoksa sağ tık
/// menüsü ve sürükleme tam adın üstünde çalışmazdı.
pub fn linked_line(
    ui: &Ui,
    actions: &mut Vec<Action>,
    ground: &Response,
    at: Pos2,
    text: Arc<Galley>,
    color: Color32,
    spots: impl FnOnce() -> Vec<Spot>,
) -> bool {
    let whole = Rect::from_min_size(at, text.size());
    ui.painter().galley(at, text.clone(), color);
    let Some(pointer) = ground.hover_pos().filter(|pointer| whole.contains(*pointer)) else {
        return false;
    };
    let edge = |byte: usize| {
        let cursor = CCursor::new(text.text()[..byte].chars().count());
        at.x + text.pos_from_cursor(cursor).left()
    };
    let place = |(range, action): Spot| {
        let part = Rect::from_x_y_ranges(edge(range.start)..=edge(range.end), whole.y_range());
        part.contains(pointer).then_some((part, action))
    };
    let Some((part, action)) = spots().into_iter().find_map(place) else { return false };
    let bright = colors().text;
    let painter = ui.painter().with_clip_rect(part.intersect(ui.clip_rect()));
    painter.galley_with_override_text_color(at, text, bright);
    let below = Rect::from_x_y_ranges(part.x_range(), whole.bottom() - 2.0..=whole.bottom() - 1.0);
    ui.painter().rect_filled(below.round_to_pixels(ui.pixels_per_point()), CornerRadius::ZERO, bright);
    ui.set_cursor_icon(CursorIcon::PointingHand);
    if ground.clicked() {
        actions.push(action);
    }
    true
}

/// Başlıklardaki gibi arkasında tıklanacak bir zemin olmayan yazı. `order`: kaçıncı satır.
pub fn named_line(
    ui: &Ui,
    actions: &mut Vec<Action>,
    order: usize,
    at: Pos2,
    text: Arc<Galley>,
    names: &[Name],
) {
    let rect = Rect::from_min_size(at, text.size());
    let ground = ui.interact(rect, ui.scope_id().with(("names", order)), Sense::click());
    let said = text.clone();
    linked_line(ui, actions, &ground, at, text, colors().muted, || name_spots(said.text(), names));
}

/// Adların yazıdaki yerleri; basılınca sayfaları açılır.
pub fn name_spots(text: &str, names: &[Name]) -> Vec<Spot> {
    let mut from = 0;
    let find = |name: &Name| {
        let start = from + text[from..].find(&name.text)?;
        from = start + name.text.len();
        let target = Target::of_page(Link::new(&name.id), &name.text);
        Some((start..from, Action::Open(target)))
    };
    names.iter().filter_map(find).collect()
}

#[derive(Clone, Copy, PartialEq)]
pub enum RowState {
    Idle,
    /// Seçili şarkı bu ama şu an ses çıkmıyor.
    Current,
    Playing,
}

/// Uzun listelerde yalnızca ekrana sığan satırları çizer; 5000 şarkı da olsa hızlı kalır.
///
/// `movable` ise satırlar sürüklenebilir. Bırakılınca hangi satırın kaçıncının önüne
/// taşındığını döner.
pub fn rows(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    scroll_to: Option<usize>,
    tracks: &[Track],
    movable: bool,
    mut draw: impl FnMut(&mut Ui, Rect, usize, &Track),
) -> Option<(usize, usize)> {
    ui.spacing_mut().item_spacing.y = 0.0;
    let grabbed = ui.scope_id().with("grabbed");
    let view = ui.max_rect();
    let mut area = ScrollArea::vertical().id_salt(id).auto_shrink(false);
    if let Some(row) = scroll_to {
        area = area.vertical_scroll_offset(row as f32 * ROW);
    }
    let sense = if movable { Sense::drag() } else { Sense::hover() };
    let output = area.show_rows(ui, ROW, tracks.len(), |ui, range| {
        let start = ui.cursor().min - vec2(0.0, range.start as f32 * ROW);
        let width = ui.available_width() - GUTTER;
        for i in range {
            let (rect, row) = ui.allocate_exact_size(vec2(width, ROW), sense);
            if row.drag_started() {
                ui.data_mut(|d| d.insert_temp(grabbed, i));
            }
            draw(ui, rect, i, &tracks[i]);
        }
        let from = ui.data(|d| d.get_temp::<usize>(grabbed))?;
        let (at, down, dragging) = ui.input(|i| {
            (i.pointer.interact_pos(), i.pointer.primary_down(), i.pointer.is_decidedly_dragging())
        });
        if !down {
            ui.data_mut(|d| d.remove::<usize>(grabbed));
        }
        let at = at.filter(|_| dragging && from < tracks.len())?;
        let to = ((at.y - start.y) / ROW).round().clamp(0.0, tracks.len() as f32);
        let row = |index: f32| Rect::from_min_size(start + vec2(0.0, index * ROW), vec2(width, ROW));
        if !down {
            let to = to as usize;
            return (to != from && to != from + 1).then_some((from, to));
        }
        // Taşınan satır sönük, bırakılacağı yer çizgiyle belli.
        let faded = colors().background.gamma_multiply(0.55);
        ui.painter().rect_filled(row(from as f32), CornerRadius::ZERO, faded);
        let mark = row(to).left_top();
        let mark = Rect::from_min_size(mark - vec2(0.0, 1.5), vec2(width, 3.0));
        ui.painter().rect_filled(mark, CornerRadius::same(1), colors().accent);
        ui.set_cursor_icon(CursorIcon::Grabbing);
        // Kenara gelince liste de kaysın.
        let (above, below) = (view.top() + 36.0 - at.y, at.y - view.bottom() + 36.0);
        let speed = above.max(0.0) - below.max(0.0);
        if speed != 0.0 {
            ui.scroll_with_delta(vec2(0.0, speed.clamp(-36.0, 36.0) * 0.4));
            ui.ctx().request_repaint();
        }
        None
    });
    output.inner
}

/// Fare gelince yumuşakça beliren zemin.
pub fn hover_ground(ui: &Ui, rect: Rect, item: &Response, active: bool, radius: u8) {
    let id = item.id.with("hover");
    let hover = ui.ctx().animate_bool_with_time(id, item.contains_pointer(), 0.1);
    let alpha = (hover * 18.0) as u8 + if active { 24 } else { 0 };
    if alpha > 0 {
        ui.painter().rect_filled(rect, CornerRadius::same(radius), colors().over(alpha));
    }
}

/// Şarkı satırının seçenekleri.
#[derive(Clone, Copy, Default)]
pub struct Row {
    /// Listedeki yeri; aynı şarkı iki kez geçerse karışmasınlar.
    pub order: usize,
    /// Albümde kapak yerine sıra numarası yazılır.
    pub numbered: bool,
    pub place: Place,
}

/// Satır nerede duruyor? Menüdeki "kaldır" buna göre değişir.
#[derive(Clone, Copy, Default)]
pub enum Place {
    #[default]
    Elsewhere,
    Queue,
    /// Kendi çalma listemiz.
    OwnList,
}

/// Oynat düğmesine basıldı mı? Alışkanlıkla çift tıklanınca ikincisi sayılmaz; yoksa şarkı
/// açıldığı gibi dururdu.
pub fn play_pressed(ui: &Ui, button: &Response) -> bool {
    button.clicked() && first_press(ui, button.id)
}

/// Çift tık sayılacak kadar yakında bir daha basıldıysa `false`.
pub fn first_press(ui: &Ui, id: Id) -> bool {
    let habit = ui.ctx().options(|options| options.input_options.max_double_click_delay);
    let now = ui.input(|i| i.time);
    let last = ui.data(|d| d.get_temp::<f64>(id));
    ui.data_mut(|d| d.insert_temp(id, now));
    last.is_none_or(|last| now - last > habit)
}

/// Bir şarkı satırı; menüsünü kendi yönetir. Soldaki oynat düğmesine basıldıysa ya da satır
/// çift tıklandıysa `true`. Tek tık yalnızca sanatçının ve albümün adında iş görür.
pub fn track_row(ui: &Ui, kit: &mut Kit<'_>, rect: Rect, track: &Track, options: Row) -> bool {
    let c = colors();
    let id = ui.scope_id().with(("row", options.order, &track.id));
    let row = ui.interact(rect, id, Sense::click());
    let state = kit.state(&track.id);
    let edge = 40.0;
    let cover = Rect::from_center_size(
        pos2(rect.left() + 8.0 + edge / 2.0, rect.center().y),
        vec2(edge, edge),
    );
    let side = Rect::from_center_size(pos2(rect.right() - 24.0, rect.center().y), vec2(34.0, 34.0));
    // Satırdan sonra eklenen alan üstte kalır, tıklamayı önce o alır.
    let more = ui.interact(side, id.with("more"), Sense::click());
    let thumb = side.translate(vec2(-38.0, 0.0));
    let like = ui.interact(thumb, id.with("like"), Sense::click());
    // Kapağın çevresindeki boşluk da düğmeden sayılır, ıskalaması zor olsun.
    let play = ui.interact(cover.expand(8.0), id.with("play"), Sense::click());
    let play = play.on_hover_cursor(CursorIcon::PointingHand);
    let liked = track.rating == Some(Rating::Liked);
    let pointed = ui.rect_contains_pointer(rect);
    if pointed {
        kit.hovered = Some(track.id.clone());
    }
    hover_ground(ui, rect.shrink2(vec2(0.0, 1.0)), &row, state != RowState::Idle, 6);

    let busy = pointed || state != RowState::Idle;
    if options.numbered {
        if !busy {
            let font = fonts::regular(14.5);
            let text = (options.order + 1).to_string();
            ui.painter().text(cover.center(), Align2::CENTER_CENTER, text, font, c.muted);
        }
    } else {
        let tint = kit.cover(ui, track.thumb.as_deref(), cover);
        kit.item_tint = kit.item_tint.or(tint);
        if busy {
            let shade = Color32::from_black_alpha(if play.hovered() { 185 } else { 140 });
            ui.painter().rect_filled(cover, corner(cover, false), shade);
        }
    }
    if busy {
        let color = if options.numbered { c.text } else { Color32::WHITE };
        if pointed {
            if options.numbered && play.hovered() {
                ui.painter().circle_filled(cover.center(), 18.0, c.over(28));
            }
            let icon = if state == RowState::Playing { icons::PAUSE } else { icons::PLAY };
            icons::paint(ui, icon, cover.center(), if play.hovered() { 26.0 } else { 22.0 }, color);
        } else {
            equalizer(ui, cover.center(), state == RowState::Playing, color);
        }
    }

    let left = cover.right() + 14.0;
    let taken = match (pointed, liked, track.seconds) {
        (true, ..) => 86.0,
        (_, true, _) => 82.0,
        (_, _, Some(_)) => 52.0,
        _ => 12.0,
    };
    let mut width = rect.right() - left - taken;
    let mut on_name = false;
    // Geniş satırda albüm kendi sütununa geçer.
    if let Some(album) = track.album.as_ref().filter(|_| rect.width() > 620.0) {
        let at = rect.left() + rect.width() * 0.62;
        let text = line(ui, album, fonts::regular(13.5), c.muted, rect.right() - 90.0 - at);
        let place = pos2(at, rect.center().y - text.size().y / 2.0);
        let spot = || album_of(track).map(|target| (0..album.len(), Action::Open(target)));
        let spots = || spot().into_iter().collect();
        on_name |= linked_line(ui, kit.actions, &row, place, text, c.muted, spots);
        width = at - left - 16.0;
    }
    let title = line(ui, &track.title, fonts::bold(14.5), c.text, width);
    ui.painter().galley(pos2(left, rect.center().y - 19.0), title, c.text);
    let artist = line(ui, &track.artist, fonts::regular(13.5), c.muted, width);
    let place = pos2(left, rect.center().y + 1.0);
    let spots = || name_spots(&track.artist, &track.credits());
    on_name |= linked_line(ui, kit.actions, &row, place, artist, c.muted, spots);

    let menu_open = Popup::menu(&more).is_open();
    if pointed || menu_open {
        icon_shape(ui, &more, icons::MORE, 20.0, c.text);
    } else if let Some(seconds) = track.seconds {
        let at = pos2(rect.right() - 12.0, rect.center().y);
        let font = fonts::regular(13.0);
        ui.painter().text(at, Align2::RIGHT_CENTER, clock(seconds), font, c.muted);
    }
    if pointed || menu_open {
        let (icon, color) = if liked { (icons::LIKE_ON, c.accent) } else { (icons::LIKE, c.text) };
        icon_shape(ui, &like, icon, 18.0, color);
        if like.on_hover_text(if liked { "Beğeniyi kaldır" } else { "Beğen" }).clicked() {
            let rating = if liked { Rating::None } else { Rating::Liked };
            kit.actions.push(Action::Rate(track.clone(), rating));
        }
    } else if liked {
        icons::paint(ui, icons::LIKE_ON, thumb.center(), 16.0, c.accent);
    }
    Popup::menu(&more).show(|ui| track_menu(ui, track, options, kit.actions));
    Popup::context_menu(&row).show(|ui| track_menu(ui, track, options, kit.actions));
    Popup::context_menu(&play).show(|ui| track_menu(ui, track, options, kit.actions));
    play_pressed(ui, &play) || (row.double_clicked() && !on_name)
}

/// Şarkının ⋮ ve sağ tık menüsü.
pub fn track_menu(ui: &mut Ui, track: &Track, row: Row, actions: &mut Vec<Action>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    if menu_item(ui, icons::RADIO, "Radyo başlat") {
        actions.push(Action::Radio(track.clone()));
    }
    if menu_item(ui, icons::NEXT_UP, "Sıradaki olarak çal") {
        actions.push(Action::PlayNext(track.clone()));
    }
    if menu_item(ui, icons::ENQUEUE, "Sıraya ekle") {
        actions.push(Action::Enqueue(track.clone()));
    }
    if menu_item(ui, icons::ADD, "Oynatma listesine ekle") {
        let song = Addition::Videos(vec![track.id.clone()]);
        actions.push(Action::AddTo(track.title.clone(), song));
    }
    if let Some(saved) = track.saved {
        let text = if saved { "Kitaplıktan kaldır" } else { "Kitaplığa ekle" };
        if menu_item(ui, if saved { icons::CHECK } else { icons::LIBRARY }, text) {
            actions.push(Action::Save(track.clone()));
        }
    }
    let liked = track.rating == Some(Rating::Liked);
    let (icon, text) = if liked { (icons::LIKE_ON, "Beğeniyi kaldır") } else { (icons::LIKE, "Beğen") };
    if menu_item(ui, icon, text) {
        let rating = if liked { Rating::None } else { Rating::Liked };
        actions.push(Action::Rate(track.clone(), rating));
    }
    match row.place {
        Place::Queue => {
            if menu_item(ui, icons::CLOSE, "Sıradan kaldır") {
                actions.push(Action::Remove(row.order));
            }
        }
        Place::OwnList
            if matches!(track.origin, Some(Origin::List(_)))
                && menu_item(ui, icons::CLOSE, "Listeden kaldır") =>
        {
            actions.push(Action::RemoveFromPage(row.order));
        }
        _ => {}
    }
    if matches!(track.origin, Some(Origin::History(_)))
        && menu_item(ui, icons::CLOSE, "Geçmişten kaldır")
    {
        actions.push(Action::ForgetPlay(track.clone()));
    }
    if let Some(target) = album_of(track)
        && menu_item(ui, icons::ALBUM, "Albüme git")
    {
        actions.push(Action::Open(target));
    }
    if let Some(id) = &track.artist_id {
        if menu_item(ui, icons::PERSON, "Sanatçıya git") {
            actions.push(Action::Open(Target::Page(Link::new(id))));
        }
        if menu_item(ui, icons::INFO, "Şarkı jeneriği") {
            actions.push(Action::Credits(track.clone()));
        }
    }
    if menu_item(ui, icons::LINK, "Bağlantıyı kopyala") {
        actions.push(Action::CopyLink(address::of_track(track)));
    }
    if menu_item(ui, icons::ALARM, "Bununla uyan") {
        actions.push(Action::WakeWith(Wake::Song(track.clone())));
    }
}

/// Albümün, listenin ya da podcast'in menüsü. `playlist`: asıl kimliği, biliniyorsa.
pub fn list_menu(ui: &mut Ui, list: &Playlist, playlist: Option<&str>, actions: &mut Vec<Action>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let id = list_id(list, playlist);
    if menu_item(ui, icons::SHUFFLE, "Karışık çal") {
        actions.push(Action::PlayList { list: list.clone(), shuffle: true });
    }
    if let Some(radio) = list_radio(list, playlist)
        && menu_item(ui, icons::RADIO, "Radyo başlat")
    {
        actions.push(Action::PlayStation(radio));
    }
    if menu_item(ui, icons::NEXT_UP, "Sıradaki olarak çal") {
        actions.push(Action::EnqueueList { list: list.clone(), next: true });
    }
    if menu_item(ui, icons::ENQUEUE, "Sıraya ekle") {
        actions.push(Action::EnqueueList { list: list.clone(), next: false });
    }
    if let Some(id) = id
        && menu_item(ui, icons::ADD, "Oynatma listesine ekle")
    {
        actions.push(Action::AddTo(list.title.clone(), Addition::List(id.to_owned())));
    }
    if menu_item(ui, icons::ALARM, "Bununla uyan") {
        actions.push(Action::WakeWith(Wake::List(list.clone())));
    }
    // Kendi karışıklarımızın internette bir adresi yok.
    if !mixes::is_mix(&list.id) && menu_item(ui, icons::LINK, "Bağlantıyı kopyala") {
        actions.push(Action::CopyLink(address::of_list(list, playlist)));
    }
}

/// Listenin asıl kimliği. Albümünki ancak sayfası açılınca öğreniliyor.
fn list_id<'a>(list: &'a Playlist, playlist: Option<&'a str>) -> Option<&'a str> {
    playlist.or_else(|| list.id.starts_with("VL").then(|| bare(&list.id)))
}

/// Listeye benzeyen şarkıların radyosu.
pub fn list_radio(list: &Playlist, playlist: Option<&str>) -> Option<String> {
    let id = list_id(list, playlist)?;
    (id.starts_with("PL") || id.starts_with("OLAK")).then(|| format!("RDAMPL{id}"))
}

pub fn album_of(track: &Track) -> Option<Target> {
    Some(Target::List(Playlist {
        id: track.album_id.clone()?,
        title: track.album.clone().unwrap_or_default(),
        thumb: track.thumb.clone(),
        ..Playlist::default()
    }))
}

pub fn menu_item(ui: &mut Ui, icon: Icon, text: &str) -> bool {
    let (_, item) = ui.allocate_exact_size(vec2(248.0, 36.0), Sense::click());
    paint_item(ui, icon, text, &item);
    item.clicked()
}

/// Menü satırının görünüşü.
pub fn paint_item(ui: &Ui, icon: Icon, text: &str, item: &Response) {
    let (c, rect) = (colors(), item.rect);
    if item.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(6), c.over(24));
    }
    let at = pos2(rect.left() + 22.0, rect.center().y + BESIDE);
    icons::paint(ui, icon, at, 20.0, c.text);
    let at = pos2(rect.left() + 48.0, rect.center().y);
    ui.painter().text(at, Align2::LEFT_CENTER, text, fonts::regular(14.0), c.text);
}

/// Kapaklı kutu: albüm, liste, sanatçı ya da şarkı.
pub fn card(ui: &Ui, kit: &mut Kit<'_>, card: &Card, rect: Rect, order: usize) {
    let c = colors();
    let id = ui.scope_id().with(("card", order, &card.title));
    let mut response = ui.interact(rect, id, Sense::click());
    // Şarkılar satırlardaki gibi çift tıkla çalar; sayfa açan kutular tek tıkla.
    if !matches!(card.target, Target::Song(_)) {
        response = response.on_hover_cursor(CursorIcon::PointingHand);
    }
    let round = card.is_artist();
    let cover = Rect::from_min_size(rect.min, vec2(rect.width(), rect.width()));
    let tint = kit.picture(ui, card.thumb.as_deref(), cover, round);
    kit.item_tint = kit.item_tint.or(tint);

    let state = match &card.target {
        Target::Song(track) => kit.state(&track.id),
        _ => RowState::Idle,
    };
    let pointed = response.contains_pointer();
    let hover = ui.ctx().animate_bool_with_time(id.with("hover"), pointed, 0.14);
    if hover > 0.0 {
        let shade = Color32::from_black_alpha((hover * 90.0) as u8);
        ui.painter().rect_filled(cover, corner(cover, round), shade);
    }
    let center = cover.right_bottom() - vec2(30.0, 30.0);
    let mut play = false;
    if !matches!(card.target, Target::Page(_)) {
        let button = Rect::from_center_size(center, vec2(42.0, 42.0));
        let button = ui.interact(button, id.with("play"), Sense::click());
        let button = button.on_hover_cursor(CursorIcon::PointingHand);
        let shown = if state == RowState::Idle { hover } else { 1.0 };
        if shown > 0.0 {
            let size = if button.hovered() { 23.0 } else { 21.0 };
            ui.painter().circle_filled(center, size, Color32::from_black_alpha((shown * 170.0) as u8));
            let color = Color32::WHITE.gamma_multiply(shown);
            match state {
                RowState::Playing if pointed => icons::paint(ui, icons::PAUSE, center, 24.0, color),
                RowState::Playing => equalizer(ui, center, true, color),
                _ => icons::paint(ui, icons::PLAY, center, 24.0, color),
            }
        }
        play = play_pressed(ui, &button);
    }

    let place = |text: &Galley, y: f32| {
        let left = if round { cover.center().x - text.size().x / 2.0 } else { rect.left() };
        pos2(left, cover.bottom() + y)
    };
    let title = line(ui, &card.title, fonts::bold(15.0), c.text, rect.width());
    let spots = || match &card.target {
        Target::Song(_) => Vec::new(),
        target => vec![(0..card.title.len(), Action::Open(target.clone()))],
    };
    let at = place(&title, 10.0);
    let mut on_name = linked_line(ui, kit.actions, &response, at, title, c.text, spots);
    let subtitle = line(ui, &card.subtitle, fonts::regular(13.5), c.muted, rect.width());
    let spots = || name_spots(&card.subtitle, &card.names);
    let at = place(&subtitle, 31.0);
    on_name |= linked_line(ui, kit.actions, &response, at, subtitle, c.muted, spots);

    match &card.target {
        Target::Song(track) => {
            if pointed {
                kit.hovered = Some(track.id.clone());
            }
            if play || (response.double_clicked() && !on_name) {
                kit.actions.push(Action::Play(track.clone()));
            }
            Popup::context_menu(&response).show(|ui| track_menu(ui, track, Row::default(), kit.actions));
        }
        Target::List(list) if play => {
            kit.actions.push(Action::PlayList { list: list.clone(), shuffle: false });
        }
        target if response.clicked() => {
            if !on_name {
                kit.actions.push(Action::Open(target.clone()));
            }
        }
        Target::List(list) => {
            Popup::context_menu(&response).show(|ui| list_menu(ui, list, None, kit.actions));
        }
        Target::Page(link) if round => {
            Popup::context_menu(&response).show(|ui| {
                if menu_item(ui, icons::LINK, "Bağlantıyı kopyala") {
                    kit.actions.push(Action::CopyLink(address::of_artist(&link.id)));
                }
            });
        }
        Target::Page(_) | Target::Results(_) => {}
    }
}

/// Süzgeç düğmesi. Genişliği yazısına göre; yerleştirmek için önce `chip_width`.
pub fn chip(ui: &Ui, rect: Rect, text: &str, selected: bool) -> bool {
    let c = colors();
    let response = ui.interact(rect, ui.scope_id().with(("chip", text)), Sense::click());
    let round = CornerRadius::same(8);
    let (fill, color) = if selected { (c.text, c.inverse()) } else { (c.over(26), c.text) };
    ui.painter().rect_filled(rect, round, fill);
    if response.hovered() && !selected {
        ui.painter().rect_filled(rect, round, c.over(20));
    }
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, fonts::bold(13.5), color);
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// Tek satırda yana kayan süzgeçler. Basılanın sırasını döner.
pub fn chip_strip<'a>(
    ui: &mut Ui,
    rect: Rect,
    names: impl Iterator<Item = &'a str>,
    selected: usize,
) -> Option<usize> {
    let mut left = 0.0;
    let place = |name: &'a str| {
        let text = line(ui, name, fonts::bold(13.5), colors().text, 400.0);
        let at = (left, text.size().x + 24.0, name);
        left += at.1 + 10.0;
        at
    };
    let places = names.map(place).collect::<Vec<_>>();
    let mut area = rect;
    if left - 10.0 > rect.width() {
        area.max.x -= 92.0;
    }
    let end = (left - 10.0 - area.width()).max(0.0);
    let id = ui.scope_id().with("chips");
    if end > 0.0 {
        strip_arrows(ui, id, rect.right_center(), end, area.width() * 0.8);
    }
    let offset = strip_offset(ui, id, area, end);
    region(ui, "strip", area, |ui| {
        let mut clicked = None;
        for (i, (left, width, name)) in places.into_iter().enumerate() {
            let min = area.min + vec2(left - offset, 0.0);
            if chip(ui, Rect::from_min_size(min, vec2(width, area.height())), name, i == selected) {
                clicked = Some(i);
            }
        }
        clicked
    })
}

/// Yan yana süzgeçler; sığmayanlar alt satıra geçer. Basılanın sırasını döner.
pub fn chips<'a>(
    ui: &mut Ui,
    names: impl Iterator<Item = &'a str>,
    selected: Option<usize>,
) -> Option<usize> {
    let mut clicked = None;
    let origin = ui.cursor().min;
    let width = ui.available_width();
    let mut at = vec2(0.0, 0.0);
    for (i, name) in names.enumerate() {
        let text = line(ui, name, fonts::bold(13.5), colors().text, 400.0);
        let size = vec2(text.size().x + 24.0, 34.0);
        if at.x > 0.0 && at.x + size.x > width {
            at = vec2(0.0, at.y + size.y + 8.0);
        }
        if chip(ui, Rect::from_min_size(origin + at, size), name, selected == Some(i)) {
            clicked = Some(i);
        }
        at.x += size.x + 10.0;
    }
    ui.allocate_exact_size(vec2(width, at.y + 34.0), Sense::hover());
    clicked
}

/// Yana kayan bir şeridin nerede durduğu. `end`: kayabileceği en uzak nokta.
pub fn strip_offset(ui: &Ui, id: Id, rect: Rect, end: f32) -> f32 {
    let mut target = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
    if ui.rect_contains_pointer(rect) {
        target -= ui.input(|i| i.smooth_scroll_delta.x); // dokunmatik yüzey ya da shift + tekerlek
    }
    target = target.clamp(0.0, end.max(0.0));
    ui.data_mut(|d| d.insert_temp(id, target));
    ui.ctx().animate_value_with_time(id.with("offset"), target, 0.22).round_to_pixels(ui.pixels_per_point())
}

/// Şeridi sağa sola götüren yuvarlak düğmeler; `right`, sağ kenarlarının yeri.
pub fn strip_arrows(ui: &Ui, id: Id, right: Pos2, end: f32, step: f32) {
    let c = colors();
    let target = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
    let arrows = [(icons::RIGHT, 1.0, target < end - 1.0), (icons::LEFT, -1.0, target > 1.0)];
    for (i, (icon, direction, enabled)) in arrows.into_iter().enumerate() {
        let center = right - vec2(16.0 + 42.0 * i as f32, 0.0);
        let sense = if enabled { Sense::click() } else { Sense::hover() };
        let rect = Rect::from_center_size(center, vec2(34.0, 34.0));
        let button = ui.interact(rect, id.with(("arrow", i)), sense);
        if enabled && button.hovered() {
            ui.painter().circle_filled(center, 17.0, c.over(26));
        }
        ui.painter().circle_stroke(center, 16.5, Stroke::new(1.0, c.over(36)));
        let color = if enabled { c.text } else { c.over(70) };
        icons::paint(ui, icon, center, 16.0, color);
        if button.clicked() {
            let target = (target + direction * step).clamp(0.0, end);
            ui.data_mut(|d| d.insert_temp(id, target));
            ui.ctx().request_repaint();
        }
    }
}

/// Çerçeveli, yuvarlak kenarlı düğme ("Daha fazla" gibi). `at`, `align` ile gösterilen
/// kenarının yeri. Basıldı mı ve genişliği ne, onu döner.
pub fn outlined(ui: &Ui, at: Pos2, align: Align2, text: &str) -> (bool, f32) {
    let c = colors();
    let label = line(ui, text, fonts::bold(13.0), c.text, 300.0);
    let size = vec2(label.size().x + 28.0, 34.0);
    let rect = align.anchor_size(at, size);
    let button = ui.interact(rect, ui.scope_id().with(("outlined", text)), Sense::click());
    let round = CornerRadius::same(17);
    if button.hovered() {
        ui.painter().rect_filled(rect, round, c.over(24));
    }
    ui.painter().rect_stroke(rect, round, Stroke::new(1.0, c.over(46)), StrokeKind::Inside);
    ui.painter().galley(rect.center() - label.size() / 2.0, label, c.text);
    (button.on_hover_cursor(CursorIcon::PointingHand).clicked(), size.x)
}

/// Yazı renginde dolu düğme; sayfadaki asıl eylem.
pub fn primary_button(ui: &mut Ui, text: &str) -> bool {
    let c = colors();
    let label = line(ui, text, fonts::bold(14.0), c.inverse(), 400.0);
    let (rect, button) = ui.allocate_exact_size(vec2(label.size().x + 32.0, 36.0), Sense::click());
    let fill = if button.hovered() { c.text.gamma_multiply(0.88) } else { c.text };
    ui.painter().rect_filled(rect, CornerRadius::same(18), fill);
    ui.painter().galley(rect.center() - label.size() / 2.0, label, c.inverse());
    button.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// Yuvarlak zeminli simge düğmesi.
pub fn round_button(ui: &Ui, name: &str, center: Pos2, size: f32, icon: Icon, hint: &str) -> Response {
    let rect = Rect::from_center_size(center, vec2(size, size));
    let button = ui.interact(rect, ui.scope_id().with(name), Sense::click());
    let alpha = if button.hovered() { 46 } else { 26 };
    ui.painter().circle_filled(center, size / 2.0, colors().over(alpha));
    icons::paint(ui, icon, center, half(size), colors().text);
    button.on_hover_text(hint)
}

pub fn small_icon(ui: &Ui, name: &str, icon: Icon, rect: Rect, hint: &str, color: Color32) -> bool {
    let button = ui.interact(rect, ui.scope_id().with(name), Sense::click());
    icon_shape(ui, &button, icon, half(rect.width()), color);
    button.on_hover_text(hint).clicked()
}

/// Düğmenin yarısından biraz büyük, çift sayılı simge boyu: ortası piksele denk gelsin.
pub fn half(button: f32) -> f32 {
    (button * 0.275).round() * 2.0
}

/// Simge ve fare üstündeyken arkasında beliren daire.
pub fn icon_shape(ui: &Ui, button: &Response, icon: Icon, size: f32, color: Color32) {
    let rect = button.rect;
    if button.hovered() {
        ui.painter().circle_filled(rect.center(), rect.width() / 2.0, colors().over(28));
    }
    icons::paint(ui, icon, rect.center(), size, color);
}

/// Beğenince simgeden saçılan halka ve parçacıklar. `t`: 0'dan 1'e.
pub fn burst(ui: &Ui, center: Pos2, size: f32, t: f32) {
    let out = 1.0 - (1.0 - t).powi(3);
    let left = 1.0 - t;
    let ring = Stroke::new(size * 0.16 * left, colors().accent.gamma_multiply(left));
    ui.painter().circle_stroke(center, size * (0.5 + 0.9 * out), ring);
    let paints = [colors().accent, Color32::from_rgb(0xFF, 0xB3, 0x1A), Color32::from_rgb(0x3E, 0xA6, 0xFF)];
    for i in 0..12 {
        let angle = i as f32 / 12.0 * std::f32::consts::TAU + 0.26;
        let far = size * (0.55 + if i % 2 == 0 { 1.35 } else { 1.0 } * out);
        let at = center + egui::Vec2::angled(angle) * far;
        ui.painter().circle_filled(at, size * 0.11 * left.sqrt(), paints[i % 3].gamma_multiply(left.sqrt()));
    }
    ui.ctx().request_repaint();
}

/// Hazırsa içeriği, değilse bekleme halkasını ya da neden olmadığını çizer.
pub fn lazy<T>(ui: &mut Ui, value: &Lazy<T>, show: impl FnOnce(&mut Ui, &T)) {
    let c = colors();
    let center = ui.max_rect().center();
    match value {
        Lazy::Ready(value) => show(ui, value),
        Lazy::NotAsked | Lazy::Loading => spinner(ui, center, 30.0, c.muted),
        Lazy::Missing(why) => {
            let text = wrapped(ui, why, fonts::regular(15.0), c.muted, ui.max_rect().width() - 40.0);
            ui.painter().galley(center - text.size() / 2.0, text, c.muted);
        }
    }
}

/// Açma kapama anahtarı.
pub fn switch(ui: &Ui, name: &str, right: Pos2, on: bool) -> bool {
    let c = colors();
    let rect = Rect::from_min_size(pos2(right.x - 40.0, right.y - 11.0), vec2(40.0, 22.0));
    let id = ui.scope_id().with(("switch", name));
    let response = ui.interact(rect, id, Sense::click());
    let at = ui.ctx().animate_bool_with_time(id, on, 0.12);
    let fill = if on { c.accent } else { c.over(60) };
    ui.painter().rect_filled(rect, CornerRadius::same(11), fill);
    let knob = pos2(egui::lerp(rect.left() + 11.0..=rect.right() - 11.0, at), rect.center().y);
    ui.painter().circle_filled(knob, 8.0, Color32::WHITE);
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// Yüklenirken içeriğin geleceği yeri gösteren, hafifçe nefes alan kutu.
pub fn skeleton(ui: &Ui, rect: Rect, radius: u8, order: usize) {
    let time = ui.input(|i| i.time);
    let wave = (time * 3.0 - order as f64 * 0.35).sin() as f32 * 0.5 + 0.5;
    let color = colors().over((12.0 + 14.0 * wave) as u8);
    ui.painter().rect_filled(rect, CornerRadius::same(radius), color);
    ui.ctx().request_repaint_after(Duration::from_millis(40));
}

pub fn skeleton_rows(ui: &mut Ui, count: usize) {
    for i in 0..count {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
        let cover = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(40.0, 40.0));
        skeleton(ui, cover, 4, i);
        for (y, width) in [(12.0, 0.34), (32.0, 0.2)] {
            let min = pos2(cover.right() + 14.0, rect.top() + y);
            skeleton(ui, Rect::from_min_size(min, vec2(rect.width() * width, 11.0)), 5, i);
        }
    }
}

/// Çalan şarkının üstünde oynayan üç çubuk.
pub fn equalizer(ui: &Ui, center: Pos2, moving: bool, color: Color32) {
    let moving = moving && ui.input(|i| i.focused);
    let time = ui.input(|i| i.time);
    for (i, (speed, still)) in [(5.3, 0.45), (7.1, 0.9), (6.2, 0.6)].into_iter().enumerate() {
        let wave = (time * speed + i as f64 * 1.7).sin() as f32 * 0.5 + 0.5;
        let height = 16.0 * if moving { 0.25 + 0.75 * wave } else { still };
        let bottom = center + vec2((i as f32 - 1.0) * 5.0, 8.0);
        let rect = Rect::from_min_max(bottom - vec2(1.5, height), bottom + vec2(1.5, 0.0));
        ui.painter().rect_filled(rect, CornerRadius::same(1), color);
    }
    if moving {
        ui.ctx().request_repaint_after(Duration::from_millis(80));
    }
}

pub fn spinner(ui: &mut Ui, center: Pos2, size: f32, color: Color32) {
    let rect = Rect::from_center_size(center, vec2(size, size));
    ui.put(rect, Spinner::new().size(size).color(color));
}

/// Tek satırlık yazı; sığmazsa sonuna … koyar.
pub fn line(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32) -> Arc<Galley> {
    galley(ui, text, font, color, width, TextWrapMode::Truncate)
}

/// Genişliği dolunca alt satıra geçen yazı.
pub fn wrapped(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32) -> Arc<Galley> {
    galley(ui, text, font, color, width, TextWrapMode::Wrap)
}

fn galley(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32, wrap: TextWrapMode) -> Arc<Galley> {
    WidgetText::from(RichText::new(text).font(font).color(color)).into_galley(
        ui,
        Some(wrap),
        width.max(0.0),
        TextStyle::Body,
    )
}

/// İlerleme ve ses çubuğu. Fare basılıysa bulunduğu oranı da döner.
pub fn slider(
    ui: &Ui,
    name: &str,
    rect: Rect,
    filled: f32,
    buffered: f32,
    color: Color32,
) -> (Response, Option<f32>) {
    let c = colors();
    let id = ui.scope_id().with(name);
    let response = ui.interact(rect, id, Sense::click_and_drag());
    let pointer = response
        .interact_pointer_pos()
        .map(|p| ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0));

    let active = response.hovered() || response.dragged();
    let grown = ui.ctx().animate_bool_with_time(id.with("grown"), active, 0.1);
    let height = 3.0 + 2.0 * grown;
    let part = |fraction: f32| {
        Rect::from_min_size(
            pos2(rect.left(), rect.center().y - height / 2.0),
            vec2(rect.width() * fraction.clamp(0.0, 1.0), height),
        )
    };
    let filled = pointer.unwrap_or(filled);
    ui.painter().rect_filled(part(1.0), CornerRadius::same(2), c.over(44));
    ui.painter().rect_filled(part(buffered), CornerRadius::same(2), c.over(44));
    ui.painter().rect_filled(part(filled), CornerRadius::same(2), color);
    if grown > 0.0 {
        ui.painter().circle_filled(part(filled).right_center(), 6.5 * grown, color);
    }
    (response, pointer)
}

pub fn clock(seconds: u32) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}
