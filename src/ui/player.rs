//! Alttaki oynatıcı çubuğu ve onun açılmış hâli: büyük kapak, sıra, sözler, benzerler.

use std::time::Duration;

use egui::{
    Align2, Color32, ColorImage, Context, CornerRadius, CursorIcon, LayerId, Mesh, Order, Popup,
    PopupCloseBehavior, Pos2, Rect, Response, ScrollArea, Sense, Shape, Stroke, StrokeKind,
    TextureHandle, TextureOptions, Ui, pos2, vec2,
};

use super::settings::{speed_text, tempo_controls};
use super::widgets::*;
use super::{PADDING, divider, lyrics, pages, region};
use crate::api::{Addition, Rating, Track};
use crate::app::{Action, App, Panel, Phase, SLEEP_MINUTES, Sleep, Tab, Lazy};
use crate::fonts;
use crate::icons::{self, Icon};
use crate::settings::{Repeat, Settings};
use crate::spectrum::BARS;
use crate::tempo::Tempo;
use crate::theme::colors;

/// İlerleme çizgisinin, tutulabilsin diye çubuğun üstüne taşan payı.
pub const GRIP: f32 = 7.0;
/// Beğenme animasyonunun süresi.
const LIKED: Duration = Duration::from_millis(900);
/// Çubuğun iki ucundaki pay. Düğmeler kümeli duruyor: küme içinde bitişik, kümeler arasında bu
/// kadar boşluk var.
const EDGE: f32 = 20.0;
const BUTTON: f32 = 36.0;
const APART: f32 = 16.0;

fn volume_width(bar: Rect) -> f32 {
    if bar.width() >= 1100.0 { 88.0 } else { 64.0 }
}

/// Sağdaki beş düğmenin ve ses çizgisinin kapladığı yer, rozetler hariç.
fn right_width(bar: Rect) -> f32 {
    EDGE + 5.0 * BUTTON + 2.0 * APART + volume_width(bar) + 4.0
}

impl App {
    pub(super) fn player_bar(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let c = colors();
        let mut bar = ui.max_rect();
        bar.min.y += GRIP;
        bar.max.y = bar.min.y + super::PLAYER;
        ui.painter().rect_filled(bar, CornerRadius::ZERO, c.lit_bar(self.look.glow));
        let Some(track) = self.current_track().cloned() else { return };
        // Boş yerine tıklanınca oynatıcı sayfası açılıp kapansın; düğmeler bunun üstünde.
        let ground = ui.interact(bar, ui.scope_id().with("ground"), Sense::click());
        let y = bar.center().y;
        let total = self.active_seconds().map_or(0.0, f64::from);
        let position = match self.scrub {
            Some(at) => f64::from(at) * total,
            None => self.position().min(total),
        };

        // Orta: süreyle birlikte düğmeler. Çalma düğmesi pencerenin tam ortasında; pencere
        // sağdakilere yetmeyecek kadar darsa biraz sola kayar.
        const TO_SKIP: f32 = PLAY / 2.0 + 8.0 + BUTTON / 2.0;
        const TO_TIME: f32 = TO_SKIP + BUTTON / 2.0 + 10.0;
        let whole = line(ui, &clock(total as u32), fonts::regular(13.0), c.muted, 80.0);
        let half = TO_TIME + whole.size().x + 24.0;
        let middle = bar.center().x.min(bar.right() - right_width(bar) - half).round();

        let left = Rect::from_x_y_ranges(bar.left() + EDGE..=middle - half, bar.y_range());
        let on_name = self.now_playing(ui, &track, left, &ground, actions);
        // Alışkanlıkla çift tıklanınca açıldığı gibi kapanmasın.
        if ground.clicked() && !on_name && first_press(ui, ground.id) {
            actions.push(Action::PlayerPage(!self.player_page));
        }

        // Rakamların kuyruğu yok: satırın ortası göze bir piksel aşağıda geliyor.
        let write = |side: f32, align: Align2, text: String, color: Color32| {
            let at = pos2(middle + side * TO_TIME, y - 1.0);
            ui.painter().text(at, align, text, fonts::regular(13.0), color);
        };
        write(-1.0, Align2::RIGHT_CENTER, clock(position as u32), c.text);
        if total > 0.0 {
            write(1.0, Align2::LEFT_CENTER, clock(total as u32), c.muted);
        }
        if skip_button(ui, -1.0, pos2(middle - TO_SKIP, y), true) {
            actions.push(Action::Previous);
        }
        if play_button(ui, &self.phase, pos2(middle, y)) {
            actions.push(Action::Toggle);
        }
        if skip_button(ui, 1.0, pos2(middle + TO_SKIP, y), self.has_next()) {
            actions.push(Action::Next);
        }
        self.right_buttons(ui, bar, middle + half, actions);

        // Üst kenar: ilerleme. En son geliyor ki altındaki "boş yer" tıklamayı kapmasın.
        let rect = Rect::from_min_max(pos2(bar.left(), bar.top() - GRIP), pos2(bar.right(), bar.top() + GRIP));
        let filled = if total > 0.0 { (position / total) as f32 } else { 0.0 };
        let (response, pointer) = slider(ui, "seek", rect, filled, self.player.downloaded(), c.accent);
        if total > 0.0 {
            let over = response.hover_pos().map(|at| (at.x - rect.left()) / rect.width());
            if let Some(at) = pointer.or(over) {
                time_bubble(ui, rect, at, clock((f64::from(at) * total) as u32));
            }
            if pointer.is_some() {
                self.scrub = pointer;
            }
            if (response.drag_stopped() || response.clicked())
                && let Some(at) = self.scrub.take()
            {
                actions.push(Action::Seek(f64::from(at) * total));
            }
        }
    }

    /// Soldaki kapak, ad ve beğeni düğmeleri. Fare sanatçının ya da albümün adındaysa `true`;
    /// kapak ve şarkının adı çubuğun kendisi gibi oynatıcı sayfasını açar.
    fn now_playing(
        &mut self,
        ui: &mut Ui,
        track: &Track,
        area: Rect,
        ground: &Response,
        actions: &mut Vec<Action>,
    ) -> bool {
        let c = colors();
        const COVER: f32 = 48.0;
        const GAPS: f32 = 12.0 + 8.0;
        let around = COVER + GAPS + 3.0 * BUTTON;
        let text_width = area.width() - around;
        let title = line(ui, &track.title, fonts::bold(15.0), c.text, text_width);
        let mut spots = Vec::new();
        let (below, color) = match &self.phase {
            Phase::Failed(e) => (e.clone(), c.error),
            _ => {
                // Tek şarkılık albümlerin adı şarkınınkiyle aynı; iki kez yazmayalım.
                let same = |album: &&String| album.trim().to_lowercase() == track.title.trim().to_lowercase();
                let album = track.album.as_ref().filter(|album| !same(album));
                spots = name_spots(&track.artist, &track.credits());
                let mut text = track.artist.clone();
                if let Some(album) = album {
                    text += if text.is_empty() { "" } else { " • " };
                    let open = album_of(track).map(Action::Open);
                    spots.extend(open.map(|open| (text.len()..text.len() + album.len(), open)));
                    text += album;
                }
                (text, c.muted)
            }
        };
        let subtitle = line(ui, &below, fonts::regular(13.0), color, text_width);
        let text_width = title.size().x.max(subtitle.size().x);
        let cover = pos2(area.left(), area.center().y - COVER / 2.0);
        let cover = Rect::from_min_size(cover, vec2(COVER, COVER));

        let liked = self.just_liked(&track.id);
        let open = self.player_page;
        let mut kit = kit!(self, actions);
        let tint = kit.cover(ui, track.thumb.as_deref(), cover);
        let height = title.size().y + subtitle.size().y;
        let text = pos2(cover.right() + 12.0, (area.center().y - height / 2.0).round() - 1.0);
        let second = text + vec2(0.0, title.size().y);
        let bigger = || vec![(0..track.title.len(), Action::PlayerPage(true))];
        // Tıklamasını çubuk kendisi karşılıyor; buradan yalnızca görünüşü geliyor.
        linked_line(ui, &mut Vec::new(), ground, text, title, c.text, bigger);
        let on_name = linked_line(ui, kit.actions, ground, second, subtitle, color, || spots);
        if ground.hover_pos().is_some_and(|pointer| cover.contains(pointer)) {
            let shade = CornerRadius::same(crate::covers::radius(COVER) as u8);
            ui.painter().rect_filled(cover, shade, Color32::from_black_alpha(130));
            let icon = if open { icons::DOWN } else { icons::UP };
            icons::paint(ui, icon, cover.center(), 26.0, Color32::WHITE);
            ui.set_cursor_icon(CursorIcon::PointingHand);
        }
        if let Phase::Failed(e) = kit.phase {
            let rect = Rect::from_min_size(text, vec2(text_width, COVER));
            ui.interact(rect, ui.scope_id().with("error"), Sense::hover()).on_hover_text(e);
        }

        let rating = track.rating;
        let first = text.x + text_width + 8.0 + BUTTON / 2.0;
        let place = |i: f32| {
            Rect::from_center_size(pos2(first + i * BUTTON, area.center().y), vec2(BUTTON, BUTTON))
        };
        let ratings = [
            (Rating::Disliked, icons::DISLIKE, icons::DISLIKE_ON, "Beğenme"),
            (Rating::Liked, icons::LIKE, icons::LIKE_ON, "Beğen"),
        ];
        for (i, (value, icon, icon_on, hint)) in ratings.into_iter().enumerate() {
            let on = rating == Some(value);
            // Bilgisi gelmeden basılırsa neyi değiştirdiğimizi bilemeyiz; sönük dursun.
            let look = match (rating, on) {
                (None, _) => Look::Waiting,
                (_, true) => Look::Filled,
                _ => Look::Quiet,
            };
            let icon = if on { icon_on } else { icon };
            let rect = place(i as f32);
            let mut size = rect.width();
            if let Some(t) = liked.filter(|_| value == Rating::Liked && on) {
                burst(ui, rect.center(), 17.0, (t * 1.3).min(1.0));
                // Simge bir an büyüyüp yerine oturur.
                size *= 1.0 + 0.45 * (t * 2.2).min(1.0) * (1.0 - (t * 1.6).min(1.0));
            }
            let rect = Rect::from_center_size(rect.center(), vec2(size, size));
            if bar_icon(ui, hint, icon, rect, hint, look).clicked() && rating.is_some() {
                let rating = if on { Rating::None } else { value };
                kit.actions.push(Action::Rate(track.clone(), rating));
            }
        }
        let more = bar_icon(ui, "more", icons::MORE, place(2.0), "Diğer seçenekler", Look::Quiet);
        Popup::menu(&more).show(|ui| track_menu(ui, track, Row::default(), kit.actions));
        self.look.track_tint = tint.or(self.look.track_tint);
        on_name
    }

    /// Bu şarkı az önce beğenildiyse animasyonun neresindeyiz (0'dan 1'e).
    fn just_liked(&self, id: &str) -> Option<f32> {
        let (liked, since) = self.look.liked.as_ref()?;
        let t = since.elapsed().as_secs_f32() / LIKED.as_secs_f32();
        (liked == id && t < 1.0).then_some(t)
    }

    /// Sağdaki düğmeler ve rozetler; `limit`in soluna taşacak rozet yazılmaz.
    fn right_buttons(&mut self, ui: &mut Ui, bar: Rect, limit: f32, actions: &mut Vec<Action>) {
        let c = colors();
        let y = bar.center().y;
        // Sağdan sola dizilir.
        let mut x = bar.right() - EDGE;
        let mut place = |width: f32, gap: f32| {
            let rect = Rect::from_center_size(pos2(x - width / 2.0, y), vec2(width, BUTTON));
            x -= width + gap;
            rect
        };
        let (icon, hint) = if self.player_page {
            (icons::DOWN, "Oynatıcıyı küçült")
        } else {
            (icons::UP, "Oynatıcıyı aç")
        };
        if bar_icon(ui, "expand", icon, place(BUTTON, APART), hint, Look::Quiet).clicked() {
            actions.push(Action::PlayerPage(!self.player_page));
        }

        let hint = "Sıradakileri karıştır";
        if bar_icon(ui, "shuffle", icons::SHUFFLE, place(BUTTON, 0.0), hint, Look::Quiet).clicked() {
            actions.push(Action::Shuffle);
        }
        let repeat = self.settings.repeat;
        let (icon, hint, look) = match repeat {
            Repeat::Off => (icons::REPEAT, "Tekrar kapalı", Look::Quiet),
            Repeat::All => (icons::REPEAT, "Hepsini tekrarla", Look::On),
            Repeat::One => (icons::REPEAT_ONE, "Bu şarkıyı tekrarla", Look::On),
        };
        if bar_icon(ui, "repeat", icon, place(BUTTON, APART), hint, look).clicked() {
            actions.push(Action::Change(Settings { repeat: repeat.next(), ..self.settings.clone() }));
        }

        let volume = self.player.volume();
        let rect = place(volume_width(bar), 4.0).shrink2(vec2(0.0, 8.0));
        if let (_, Some(volume)) = slider(ui, "volume", rect, volume, 0.0, c.text) {
            actions.push(Action::Volume(volume));
        }
        let (icon, hint) =
            match volume {
            0.5.. => (icons::VOLUME, "Sesi kapat"),
            0.01.. => (icons::VOLUME_LOW, "Sesi kapat"),
            _ => (icons::MUTE, "Sesi aç"),
        };
        if bar_icon(ui, "mute", icon, place(BUTTON, 0.0), hint, Look::Quiet).clicked() {
            actions.push(Action::Mute);
        }
        let changed = self.settings.tempo() != Tempo::NORMAL;
        let look = if changed || self.sleep.is_some() { Look::On } else { Look::Quiet };
        let hint = "Hız, ton ve uyku zamanlayıcı";
        let more = bar_icon(ui, "sound", icons::EQUALIZER, place(BUTTON, 0.0), hint, look);
        let left = more.rect.left();
        Popup::menu(&more)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| self.sound_menu(ui, actions));

        let sleep = self.sleep_left().map(|left| match left {
            60.0.. => format!("{:.0} dk", (left / 60.0).ceil()),
            _ => format!("{left:.0} sn"),
        });
        let badges = [
            sleep.map(|left| (Some(icons::SLEEP), left)),
            changed.then(|| (Some(icons::TEMPO), speed_text(self.settings.speed))),
            self.kbps.map(|kbps| (None, format!("{} kbps", nominal(kbps)))),
        ];
        let mut right = left - 6.0;
        for (icon, text) in badges.into_iter().flatten() {
            let text = line(ui, &text, fonts::regular(11.5), c.quiet(), 80.0);
            let shift = if icon.is_some() { 17.0 } else { 0.0 };
            let size = text.size() + vec2(14.0 + shift, 6.0);
            let badge = Rect::from_min_size(pos2(right - size.x, y - size.y / 2.0), size);
            if badge.left() < limit {
                break;
            }
            // Çerçevesiz: basılacak bir düğme sanılmasın.
            ui.painter().rect_filled(badge, CornerRadius::same(5), c.over(20));
            if let Some(icon) = icon {
                icons::paint(ui, icon, pos2(badge.left() + 14.0, y), 14.0, c.accent);
            }
            ui.painter().galley(badge.min + vec2(7.0 + shift, 3.0), text, c.quiet());
            right = badge.left() - 6.0;
            if icon.is_none() {
                let badge = ui.interact(badge, ui.scope_id().with("quality"), Sense::hover());
                badge.on_hover_text(self.quality_note());
            }
        }
    }

    /// Çalan şarkının kalitesi neden bu?
    pub(super) fn quality_note(&self) -> &'static str {
        match (self.kbps, self.has_high, self.premium()) {
            (Some(200..), ..) => "En yüksek kalite; Premium'la gelen ses.",
            (_, _, Some(false)) => "Normal kalite. 256 kbps için Premium hesap gerekiyor.",
            (_, Some(false), _) => {
                "Bu şarkının en yüksek kalitesi bu: YouTube, kullanıcıların yüklediği remix ve \
                 cover'ların 256 kbps'ini vermiyor."
            }
            (_, Some(true), _) => "Normal kalite. Bu şarkının 256 kbps'i de var; Ayarlar > Oynatma'dan açılır.",
            _ => "Normal kalite.",
        }
    }

    /// Hız, ton ve uyku zamanlayıcı; ayar penceresini açmadan.
    fn sound_menu(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        const WIDTH: f32 = 328.0;
        let c = colors();
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.set_width(WIDTH);
        let title = |ui: &mut Ui, text: &str, now: &str| {
            let (rect, _) = ui.allocate_exact_size(vec2(WIDTH, 34.0), Sense::hover());
            let at = rect.left_center() + vec2(10.0, -1.0);
            ui.painter().text(at, Align2::LEFT_CENTER, text, fonts::bold(14.0), c.text);
            let at = rect.right_center() - vec2(10.0, 1.0);
            ui.painter().text(at, Align2::RIGHT_CENTER, now, fonts::regular(13.0), c.muted);
        };
        // Kenarlardan pay bırakarak, istediği kadar yer kaplayan bölüm.
        let inset = |ui: &mut Ui, add: &mut dyn FnMut(&mut Ui)| {
            ui.horizontal_top(|ui| {
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    ui.set_width(WIDTH - 20.0);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    add(ui);
                });
            });
        };
        title(ui, "Hız ve ton", "");
        inset(ui, &mut |ui| tempo_controls(ui, &self.settings, actions));
        divider(ui, WIDTH);
        let left = match (self.sleep, self.sleep_left()) {
            (Some(Sleep::At(..)), Some(left)) => format!("{} kaldı", clock(left.ceil() as u32)),
            (Some(Sleep::SongEnd), _) => "Şarkı bitince duracak".to_owned(),
            _ => "Süre dolunca müzik usulca durur".to_owned(),
        };
        title(ui, "Uyku zamanlayıcı", &left);
        let minutes = SLEEP_MINUTES.map(|minutes| format!("{minutes} dk"));
        let names = ["Kapalı"].into_iter().chain(minutes.iter().map(String::as_str)).chain(["Şarkı bitince"]);
        let last = SLEEP_MINUTES.len() + 1;
        let now = match self.sleep {
            None => Some(0),
            Some(Sleep::At(minutes, _)) => {
                SLEEP_MINUTES.iter().position(|choice| *choice == minutes).map(|i| i + 1)
            }
            Some(Sleep::SongEnd) => Some(last),
        };
        let mut names = Some(names);
        let mut chosen = None;
        inset(ui, &mut |ui| chosen = names.take().and_then(|names| chips(ui, names, now)));
        if let Some(i) = chosen.filter(|_| chosen != now) {
            actions.push(Action::Sleep(match i {
                0 => None,
                _ if i == last => Some(Sleep::SongEnd),
                _ => Some(Sleep::after(SLEEP_MINUTES[i - 1])),
            }));
        }
        ui.add_space(4.0);
        divider(ui, WIDTH);
        if menu_item(ui, icons::ALARM, "Müzikle uyan") {
            Popup::close_all(ui.ctx());
            actions.push(Action::Dialog(Some(Panel::Alarm)));
        }
        if menu_item(ui, icons::EQUALIZER, "Ses çıkışı ve ekolayzır") {
            Popup::close_all(ui.ctx());
            actions.push(Action::Dialog(Some(Panel::Sound)));
        }
    }

    /// Kapağın altında, çalan sesle birlikte oynayan çubuklar.
    fn visualizer(&mut self, ui: &Ui, area: Rect) {
        let c = colors();
        let passed = ui.input(|i| i.stable_dt).clamp(0.005, 0.1);
        let sound = self.player.sound().filter(|_| self.phase == Phase::Playing);
        let (sound, rate) = sound.map_or((None, 44_100.0), |(sound, rate)| (Some(sound), rate));
        let spectrum = &mut self.look.spectrum;
        let moving = spectrum.follow(sound.as_ref(), rate, passed);
        let column = area.width() / BARS as f32;
        let width = (column * 0.6).round().max(2.0);
        let scale = ui.pixels_per_point();
        let size = [(width * scale).round() as usize, bar_radius(width, scale) * 2];
        let ends = self.look.bar_ends.take().filter(|ends| ends.resolution() == size);
        let ends = self.look.bar_ends.insert(ends.unwrap_or_else(|| bar_ends(ui.ctx(), size)));
        // Hepsi tek şekil: yeniden çizilecek yer 48 ayrı parça değil tek dikdörtgen oluyor.
        let mut mesh = Mesh::with_texture(ends.id());
        for (i, bar) in spectrum.bars.iter().enumerate() {
            let x = area.left() + column * (i as f32 + 0.5);
            // Ses yokken de ince bir çizgi kalsın; yeri belli olsun.
            let height = (area.height() * bar).max(2.0);
            let rect = Rect::from_center_size(pos2(x, area.bottom() - height / 2.0), vec2(width, height));
            let color = if *bar > 0.01 { c.accent } else { c.over(50) };
            add_bar(&mut mesh, rect, color, scale);
        }
        ui.painter().add(Shape::mesh(mesh));
        if moving || sound.is_some() {
            let gpu = cfg!(target_os = "macos") && matches!(self.graphics, crate::shell::Graphics::Gpu(_));
            let step = if gpu { 16 } else { 33 };
            ui.ctx().request_repaint_after(Duration::from_millis(step));
        }
    }

    pub(super) fn player_page_view(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let area = ui.max_rect().shrink2(vec2(PADDING + 8.0, 0.0));
        let Some(track) = self.current_track().cloned() else { return };
        #[cfg(target_os = "macos")]
        let theater = self.video_mode && self.video_theater;
        #[cfg(not(target_os = "macos"))]
        let theater = false;

        let panel = (area.width() * 0.42).clamp(380.0, 620.0);
        let (left, right) = if theater {
            (area, Rect::NOTHING)
        } else {
            area.split_left_right_at_x(area.right() - panel)
        };

        #[cfg(target_os = "macos")]
        let show_video = self.video_mode;
        #[cfg(not(target_os = "macos"))]
        let show_video = false;

        let liked = self.just_liked(&track.id);
        // Görselleştirici açıksa (ve video modunda değilse) kapağın altında ona yer kalsın.
        let below = if self.settings.visualizer && !show_video { 84.0 } else { 0.0 };

        #[cfg(target_os = "macos")]
        let toggle_h = 44.0;
        #[cfg(not(target_os = "macos"))]
        let toggle_h = 0.0;

        #[cfg(target_os = "macos")]
        {
            let center_x = if theater { left.center().x } else { left.left() + (left.width() - 48.0) / 2.0 };
            let bar_y = left.top() + 26.0;
            video_mode_bar(
                ui,
                pos2(center_x, bar_y),
                self.video_mode,
                self.video_theater,
                self.video_missing,
                actions,
            );
        }

        if show_video {
            #[cfg(target_os = "macos")]
            {
                let pad_r = if theater { 0.0 } else { 48.0 };
                let avail_w = (left.width() - pad_r).max(160.0);
                let avail_h = (left.height() - toggle_h - 40.0 - below).max(90.0);
                let mut w = avail_w;
                let mut h = (w * 9.0 / 16.0).floor();
                if h > avail_h {
                    h = avail_h.floor();
                    w = (h * 16.0 / 9.0).floor();
                }
                let cx = if theater { left.center().x } else { left.left() + (left.width() - pad_r) / 2.0 };
                let cy = left.top() + toggle_h + (left.height() - toggle_h - below) / 2.0;
                let frame = Rect::from_center_size(pos2(cx.round(), cy.round()), vec2(w, h));
                self.video_rect = Some(frame);

                let c = colors();
                let round = CornerRadius::same(12);
                ui.painter().rect_filled(frame, round, Color32::from_rgb(13, 13, 15));
                ui.painter().rect_stroke(frame, round, Stroke::new(1.0, c.over(22)), StrokeKind::Inside);

                let av_status = self.video_player.status();
                // Diyalog ya da açılır menü videoyu geçici gizlediyse siyah kutu yerine kapak görünsün.
                if (self.dialog.is_some() || Popup::is_any_open(ui.ctx()))
                    && matches!((&self.video_state, av_status), (Lazy::Ready(_), crate::video::Status::Ready))
                {
                    let mut kit = kit!(self, actions);
                    let side = frame.height();
                    let thumb = Rect::from_center_size(frame.center(), vec2(side, side));
                    kit.cover(ui, track.thumb.as_deref(), thumb);
                }
                let mut retry_clicked = false;
                let failed_msg = match (&self.video_state, av_status) {
                    (Lazy::Missing(err), _) => Some(err.as_str()),
                    (Lazy::Ready(_), crate::video::Status::Failed) => Some("Video oynatılamadı"),
                    _ => None,
                };
                if let Some(err) = failed_msg {
                    let center = frame.center();
                    ui.painter().text(
                        center - vec2(0.0, 14.0),
                        Align2::CENTER_CENTER,
                        err,
                        fonts::regular(14.0),
                        c.muted,
                    );
                    let retry = Rect::from_center_size(center + vec2(0.0, 20.0), vec2(124.0, 32.0));
                    let r = ui.interact(retry, ui.scope_id().with("retry_video"), Sense::click());
                    ui.painter().rect_filled(
                        retry,
                        CornerRadius::same(16),
                        c.over(if r.hovered() { 34 } else { 20 }),
                    );
                    ui.painter().text(
                        retry.center(),
                        Align2::CENTER_CENTER,
                        "Tekrar dene",
                        fonts::bold(13.0),
                        c.text,
                    );
                    if r.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        retry_clicked = true;
                        actions.push(Action::RetryVideo);
                    }
                } else if !matches!((&self.video_state, av_status), (Lazy::Ready(_), crate::video::Status::Ready)) {
                    spinner(ui, frame.center() - vec2(0.0, 12.0), 26.0, c.accent);
                    ui.painter().text(
                        frame.center() + vec2(0.0, 18.0),
                        Align2::CENTER_CENTER,
                        "Video yükleniyor…",
                        fonts::regular(13.0),
                        c.muted,
                    );
                    ui.ctx().request_repaint_after(Duration::from_millis(120));
                }

                // Tıklama alanı düğmeden sonra tanımlanır ki "Tekrar dene" tıklamasını çalmasın.
                let button = ui.interact(frame, ui.scope_id().with("video"), Sense::click());
                if !retry_clicked && button.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    actions.push(Action::Toggle);
                }

                if let Some(t) = liked
                    && av_status != crate::video::Status::Ready
                {
                    big_thumb(ui, frame, t);
                }
            }
        } else {
            #[cfg(target_os = "macos")]
            {
                self.video_rect = None;
            }
            let side = (left.width() - 48.0).min(left.height() - toggle_h - 64.0 - below).max(80.0).floor();
            let cover = pos2(
                left.left() + (left.width() - 48.0) / 2.0,
                left.top() + toggle_h + (left.height() - toggle_h - below) / 2.0,
            );
            let cover = Rect::from_center_size(cover, vec2(side, side));
            let button = ui.interact(cover, ui.scope_id().with("cover"), Sense::click());
            let mut kit = kit!(self, actions);
            kit.cover(ui, track.thumb.as_deref(), cover);
            if button.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                kit.actions.push(Action::Toggle);
            }
            if let Some(t) = liked {
                big_thumb(ui, cover, t);
            }
            if self.settings.visualizer {
                let min = pos2(cover.left(), cover.bottom() + 20.0);
                self.visualizer(ui, Rect::from_min_size(min, vec2(side, 64.0)));
            }
        }

        if theater {
            return;
        }

        let (tabs, body) = right.split_top_bottom_at_y(right.top() + 60.0);
        if let Some(tab) = tab_row(ui, tabs, self.tab) {
            actions.push(Action::Tab(tab));
        }
        let body = Rect::from_min_max(body.min, body.max + vec2(GUTTER, 0.0));
        region(ui, ("tab", self.tab as u8), body, |ui| match self.tab {
            Tab::Queue => self.queue_view(ui, actions),
            Tab::Lyrics => {
                let speed = if self.phase == Phase::Playing { self.settings.speed } else { 0.0 };
                let now = self.position();
                let follow = &mut self.look.follow;
                let on = self.settings.translate;
                let turkish = match &self.translation {
                    Lazy::Ready(lines) if on => lines.as_slice(),
                    _ => &[],
                };
                lazy(ui, &self.lyrics, |ui, text| {
                    let (id, speed) = (&track.id, f64::from(speed));
                    if let Some(at) = lyrics::view(ui, id, text, turkish, now, speed, follow) {
                        actions.push(Action::Seek(at));
                    }
                    if !text.is_turkish() && lyrics::translate_button(ui, on, &self.translation) {
                        actions.push(Action::Translate);
                    }
                });
            }
            Tab::Related => {
                let mut kit = kit!(self, actions);
                lazy(ui, &self.related, |ui, feed| {
                    ScrollArea::vertical().id_salt(&track.id).auto_shrink(false).show(ui, |ui| {
                        ui.set_max_width(ui.available_width() - GUTTER);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (i, shelf) in feed.shelves.iter().enumerate() {
                            ui.push_id(i, |ui| pages::shelf_view(ui, &mut kit, shelf, None));
                        }
                        ui.add_space(32.0);
                    });
                });
                let hovered = kit.hovered;
                self.watch_hover(ui, hovered, actions);
            }
        });
    }

    fn queue_view(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let c = colors();
        ui.spacing_mut().item_spacing.y = 0.0;
        let width = ui.available_width() - GUTTER;
        let (rect, _) = ui.allocate_exact_size(vec2(width, 54.0), Sense::hover());
        let count = format!("{} şarkı", self.queue.len());
        let at = rect.left_center() + vec2(8.0, 4.0);
        ui.painter().text(at, Align2::LEFT_CENTER, count, fonts::regular(13.5), c.muted);
        let mut right = rect.right_center() + vec2(-8.0, 4.0);
        let (clear, taken) = outlined(ui, right, Align2::RIGHT_CENTER, "Temizle");
        if clear {
            actions.push(Action::ClearQueue);
        }
        right.x -= taken + 8.0;
        if outlined(ui, right, Align2::RIGHT_CENTER, "Listeye kaydet").0 {
            let songs = self.queue.iter().map(|track| track.id.clone()).collect();
            actions.push(Action::NewList(Some(Addition::Videos(songs))));
        }

        let (rect, _) = ui.allocate_exact_size(vec2(width, 62.0), Sense::hover());
        let title = line(ui, "Otomatik çalma", fonts::bold(14.5), c.text, rect.width() - 70.0);
        ui.painter().galley(rect.min + vec2(8.0, 10.0), title, c.text);
        let about = "Sıranın sonuna benzer içerikler ekler";
        let about = line(ui, about, fonts::regular(13.0), c.muted, rect.width() - 70.0);
        ui.painter().galley(rect.min + vec2(8.0, 31.0), about, c.muted);
        let autoplay = self.settings.autoplay;
        if switch(ui, "autoplay", pos2(rect.right() - 12.0, rect.center().y), autoplay) {
            actions.push(Action::Change(Settings { autoplay: !autoplay, ..self.settings.clone() }));
        }

        if self.stations.len() > 1 {
            let (rect, _) = ui.allocate_exact_size(vec2(width, 46.0), Sense::hover());
            let strip = Rect::from_min_size(rect.min + vec2(8.0, 0.0), vec2(width - 16.0, 34.0));
            let names = self.stations.iter().map(|station| station.title.as_str());
            if let Some(i) = chip_strip(ui, strip, names, self.station) {
                actions.push(Action::Tune(i));
            }
        }

        // Şarkı değişince liste de onu en üste getirsin.
        let moved = self.current.filter(|_| self.current != self.look.scrolled_to);
        self.look.scrolled_to = self.current;
        let current = self.current;
        let mut kit = kit!(self, actions);
        // Aynı şarkı sırada iki kez olabilir; işareti yalnızca çalan taşısın.
        let playing = kit.playing.take();
        let dropped = rows(ui, "queue", moved, &self.queue, true, |ui, rect, i, track| {
            kit.playing = playing.filter(|_| current == Some(i));
            let options = Row { order: i, place: Place::Queue, ..Row::default() };
            if track_row(ui, &mut kit, rect, track, options) {
                let same = current == Some(i) && matches!(kit.phase, Phase::Playing | Phase::Paused);
                kit.actions.push(if same { Action::Toggle } else { Action::Jump(i) });
            }
        });
        if let Some((from, to)) = dropped {
            kit.actions.push(Action::Move { from, to });
        }
        let hovered = kit.hovered;
        self.watch_hover(ui, hovered, actions);
    }
}

fn tab_row(ui: &Ui, area: Rect, now: Tab) -> Option<Tab> {
    let c = colors();
    let tabs = [(Tab::Queue, "SIRADAKİ"), (Tab::Lyrics, "ŞARKI SÖZLERİ"), (Tab::Related, "BENZER")];
    let width = area.width() / tabs.len() as f32;
    let line = Rect::from_min_max(pos2(area.left(), area.bottom() - 1.0), area.max);
    ui.painter().rect_filled(line, CornerRadius::ZERO, c.over(26));
    let mut clicked = None;
    for (i, (tab, name)) in tabs.into_iter().enumerate() {
        let min = area.min + vec2(i as f32 * width, 12.0);
        let rect = Rect::from_min_max(min, pos2(min.x + width, area.bottom()));
        let button = ui.interact(rect, ui.scope_id().with(name), Sense::click());
        let color = if tab == now || button.hovered() { c.text } else { c.muted };
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, name, fonts::bold(13.5), color);
        if tab == now {
            let mark = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 2.0), rect.max);
            ui.painter().rect_filled(mark, CornerRadius::ZERO, c.text);
        }
        if button.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            clicked = Some(tab);
        }
    }
    clicked
}

/// Beğenince kapağın üstünde beliren başparmak.
/// Ortalama hız şarkıdan şarkıya biraz oynuyor (129, 257…); bilinen adıyla yazalım.
pub(super) fn nominal(kbps: u32) -> u32 {
    [128, 256].into_iter().find(|name| kbps.abs_diff(*name) <= name / 16).unwrap_or(kbps)
}

fn big_thumb(ui: &Ui, cover: Rect, t: f32) {
    // Hızla büyür, biraz taşıp yerine oturur, sonunda solar.
    let grown = egui::emath::easing::back_out((t * 3.0).min(1.0));
    let shown = 1.0 - ((t - 0.65) / 0.35).max(0.0);
    let center = cover.center() - vec2(0.0, 14.0 * (1.0 - shown));
    let radius = (cover.width() * 0.17).clamp(40.0, 84.0);
    burst(ui, center, radius, (t * 1.25).min(1.0));
    let ground = Color32::from_black_alpha((170.0 * shown) as u8);
    ui.painter().circle_filled(center, radius * grown, ground);
    if t > 0.08 {
        let size = (radius * 0.55).round() * 2.0;
        let color = Color32::WHITE.gamma_multiply(shown);
        icons::paint(ui, icons::LIKE_ON, center, size, color);
    }
}

/// Çubuktaki bir simgenin hâli.
#[derive(Clone, Copy, PartialEq)]
enum Look {
    /// Basılabilir ama öne çıkmaz; fare gelince parlar.
    Quiet,
    On,
    /// Açık ve simgesinin dolu hâli var; ayrıca noktaya gerek yok.
    Filled,
    /// Şimdilik basılamaz.
    Waiting,
}

fn bar_icon(ui: &Ui, name: &str, icon: Icon, rect: Rect, hint: &str, look: Look) -> Response {
    let c = colors();
    let button = ui.interact(rect, ui.scope_id().with(name), Sense::click());
    let color = match look {
        Look::On | Look::Filled => c.accent,
        Look::Waiting => c.over(80),
        Look::Quiet if button.hovered() => c.text,
        Look::Quiet => c.quiet(),
    };
    icon_shape(ui, &button, icon, half(rect.width()), color);
    if look == Look::On {
        // Açık olduğu yalnızca renkten anlaşılmasın.
        ui.painter().circle_filled(rect.center_bottom() - vec2(0.0, 4.0), 1.75, color);
    }
    button.on_hover_text(hint)
}

const PLAY: f32 = 40.0;

/// Çubuğun baş düğmesi; dolu zeminli tek düğme o.
pub(super) fn play_button(ui: &mut Ui, phase: &Phase, center: Pos2) -> bool {
    let c = colors();
    let id = ui.scope_id().with("play");
    let button = ui.interact(Rect::from_center_size(center, vec2(PLAY, PLAY)), id, Sense::click());
    let over = ui.ctx().animate_bool_with_time(id.with("over"), button.hovered(), 0.12);
    let held = if button.is_pointer_button_down_on() { 2.0 } else { 0.0 };
    ui.painter().circle_filled(center, PLAY / 2.0 + 1.5 * over - held, c.text);
    let hint = match phase {
        Phase::Loading => {
            spinner(ui, center, 20.0, c.inverse());
            "Açılıyor"
        }
        Phase::Playing => {
            icons::paint(ui, icons::PAUSE, center, 24.0, c.inverse());
            "Duraklat"
        }
        _ => {
            icons::paint(ui, icons::PLAY, center, 24.0, c.inverse());
            "Oynat"
        }
    };
    button.on_hover_text(hint).clicked()
}

/// Önceki (`side` -1) ve sonraki (1) şarkı.
pub(super) fn skip_button(ui: &Ui, side: f32, center: Pos2, enabled: bool) -> bool {
    let c = colors();
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let rect = Rect::from_center_size(center, vec2(BUTTON, BUTTON));
    let button = ui.interact(rect, ui.scope_id().with(("skip", side > 0.0)), sense);
    if button.hovered() && enabled {
        ui.painter().circle_filled(center, BUTTON / 2.0, c.over(28));
    }
    let color = if enabled { c.text } else { c.over(70) };
    let (icon, hint) = if side > 0.0 { (icons::NEXT, "Sonraki") } else { (icons::PREVIOUS, "Önceki") };
    icons::paint(ui, icon, center, 22.0, color);
    button.on_hover_text(hint).clicked()
}

/// İlerleme çizgisinde farenin durduğu yerin süresi.
fn time_bubble(ui: &Ui, line: Rect, at: f32, time: String) {
    let c = colors();
    let layer = LayerId::new(Order::Tooltip, ui.scope_id().with("time"));
    let painter = ui.ctx().layer_painter(layer);
    let text = painter.layout_no_wrap(time, fonts::regular(13.0), c.text);
    let size = text.size() + vec2(16.0, 8.0);
    let half = size.x / 2.0 + 8.0;
    let x = (line.left() + line.width() * at).clamp(line.left() + half, line.right() - half);
    let rect = Rect::from_center_size(pos2(x, line.center().y - 12.0 - size.y / 2.0), size);
    painter.rect(rect, CornerRadius::same(6), c.raised, Stroke::new(1.0, c.over(28)), StrokeKind::Outside);
    painter.galley(rect.min + vec2(8.0, 4.0), text, c.text);
    if ui.input(|i| i.pointer.is_moving()) {
        ui.ctx().request_repaint_after(Duration::from_millis(16)); // fareyi geriden izlemesin
    }
}

/// Oynatıcı sayfasında Şarkı / Video geçiş kapsülü ve geniş ekran (tiyatro) düğmesi.
#[cfg(target_os = "macos")]
fn video_mode_bar(
    ui: &Ui,
    center: Pos2,
    video_mode: bool,
    theater: bool,
    missing: bool,
    actions: &mut Vec<Action>,
) {
    let c = colors();
    const PILL_W: f32 = 156.0;
    const PILL_H: f32 = 32.0;
    let pill = Rect::from_center_size(center, vec2(PILL_W, PILL_H));
    ui.painter().rect(
        pill,
        CornerRadius::same(16),
        c.over(18),
        Stroke::new(1.0, c.over(26)),
        StrokeKind::Inside,
    );

    let (left, right) = pill.shrink(2.0).split_left_right_at_x(pill.center().x);
    for (rect, label, is_video) in [(left, "Şarkı", false), (right, "Video", true)] {
        let active = video_mode == is_video;
        let enabled = !is_video || !missing;
        let sense = if enabled { Sense::click() } else { Sense::hover() };
        let resp = ui.interact(rect, ui.scope_id().with(("vmode", is_video)), sense);
        if active {
            ui.painter().rect_filled(rect, CornerRadius::same(14), c.over(46));
        } else if enabled && resp.hovered() {
            ui.painter().rect_filled(rect, CornerRadius::same(14), c.over(18));
        }
        let font = if active { fonts::bold(13.0) } else { fonts::regular(13.0) };
        let color = if !enabled {
            c.over(64)
        } else if active || resp.hovered() {
            c.text
        } else {
            c.muted
        };
        ui.painter().text(rect.center() - vec2(0.0, 0.5), Align2::CENTER_CENTER, label, font, color);
        if !enabled {
            resp.on_hover_text(crate::video::NO_VIDEO);
        } else if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && !active {
            actions.push(Action::VideoMode(is_video));
        }
    }

    if video_mode {
        let btn = Rect::from_center_size(pos2(pill.right() + 24.0, center.y), vec2(32.0, 32.0));
        let resp = ui.interact(btn, ui.scope_id().with("vtheater"), Sense::click());
        let bg = if theater {
            c.over(42)
        } else if resp.hovered() {
            c.over(24)
        } else {
            c.over(14)
        };
        ui.painter().circle_filled(btn.center(), 16.0, bg);
        let (icon, hint) = if theater {
            (icons::RESTORE, "Normal görünüm")
        } else {
            (icons::MAXIMIZE, "Videoyu genişlet")
        };
        let color = if theater || resp.hovered() { c.text } else { c.muted };
        icons::paint(ui, icon, btn.center(), 15.0, color);
        if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(hint).clicked() {
            actions.push(Action::VideoTheater(!theater));
        }
    }
}

// Görselleştirici saniyede 30 kez 48 çubuk çiziyor. egui'nin yuvarlak kutusu uzun, ince
// üçgenlerden oluştuğu için işlemciye pahalı; biz yuvarlak uçları bir kez resme döküp her karede
// çubuk başına üç dikdörtgen kopyalıyoruz: üst uç, gövde, alt uç.

/// Uçların piksel yarıçapı.
fn bar_radius(width: f32, scale: f32) -> usize {
    (width / 2.0).min(3.5).mul_add(scale, 0.01).floor().max(1.0) as usize
}

/// Üst ve alt uç alt alta; arada kalan satırlar dolu.
fn bar_ends(ctx: &Context, [width, height]: [usize; 2]) -> TextureHandle {
    let radius = height as f32 / 2.0;
    let flat = (width as f32 / 2.0 - radius).max(0.0);
    let pixel = |i: usize| {
        let x = ((i % width) as f32 + 0.5 - width as f32 / 2.0).abs();
        let y = (i / width) as f32 + 0.5 - radius;
        let inside = radius - (x - flat).max(0.0).hypot(y);
        Color32::WHITE.gamma_multiply((inside + 0.5).clamp(0.0, 1.0))
    };
    let image = ColorImage::new([width, height], (0..width * height).map(pixel).collect());
    ctx.load_texture("bar ends", image, TextureOptions::LINEAR)
}

/// Kenarları piksele oturan bir çubuk ekler; `mesh`in dokusu `bar_ends` olmalı.
fn add_bar(mesh: &mut Mesh, rect: Rect, color: Color32, scale: f32) {
    let width = (rect.width() * scale).round();
    let left = (rect.center().x * scale - width / 2.0).round();
    let bottom = (rect.bottom() * scale).round();
    let top = bottom - (rect.height() * scale).round();
    let end = (bar_radius(rect.width(), scale) as f32).min((bottom - top) / 2.0);
    // Gövde dolu renk; onun için resmin ortasındaki tek nokta yetiyor.
    let (first, middle, last) = (0.0..=1.0, 0.5..=0.5, 0.0..=1.0);
    for (y, u, v) in [
        (top..=top + end, first, 0.0..=0.5),
        (top + end..=bottom - end, middle, 0.5..=0.5),
        (bottom - end..=bottom, last, 0.5..=1.0),
    ] {
        if y.start() < y.end() {
            let part = Rect::from_x_y_ranges(left..=left + width, y);
            mesh.add_rect_with_uv(part / scale, Rect::from_x_y_ranges(u, v), color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::{Canvas, Renderer};

    /// Çubuk tam yerini doldurmalı, yalnızca köşeleri yuvarlak kalmalı.
    #[test]
    fn bars_fill_their_place() {
        const SIZE: usize = 160;
        for (scale, height) in [(1.0, 2.0), (1.0, 40.0), (1.5, 33.0), (2.0, 2.0), (2.0, 5.0), (2.0, 64.0)] {
            let bar = Rect::from_min_size(pos2(10.0, 6.0), vec2(7.0, height));
            let ctx = Context::default();
            let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, egui::Vec2::splat(SIZE as f32) / scale));
            let info = egui::ViewportInfo { native_pixels_per_point: Some(scale), ..Default::default() };
            let viewports = [(egui::ViewportId::ROOT, info)].into_iter().collect();
            let input = egui::RawInput { screen_rect, viewports, ..Default::default() };
            let mut ends = None;
            let mut output = ctx.run_ui(input, |ui| {
                let size = [(7.0 * scale).round() as usize, bar_radius(7.0, scale) * 2];
                let ends = ends.get_or_insert_with(|| bar_ends(ui.ctx(), size));
                let mut mesh = Mesh::with_texture(ends.id());
                add_bar(&mut mesh, bar, Color32::WHITE, scale);
                ui.painter().add(Shape::mesh(mesh));
            });
            let mut renderer = Renderer::default();
            renderer.update_textures(&output.textures_delta);
            output.textures_delta.clear();
            let areas = renderer.damage((SIZE, SIZE), scale, output.shapes);
            let primitives = ctx.tessellate(renderer.shapes_in(&areas), scale);
            let mut pixels = vec![0; SIZE * SIZE];
            let mut canvas = Canvas { pixels: &mut pixels, width: SIZE, top: 0 };
            renderer.paint(&mut canvas, areas[0], Color32::BLACK, scale, &primitives);

            let place = (bar * scale).expand(1.0);
            let lit = |i: usize| pos2((i % SIZE) as f32 + 0.5, (i / SIZE) as f32 + 0.5);
            assert!((0..SIZE * SIZE).all(|i| pixels[i] == 0 || place.contains(lit(i))), "{scale} {height}: taşıyor");
            let filled = pixels.iter().map(|pixel| (pixel & 0xff) as f32 / 255.0).sum::<f32>();
            let whole = (7.0 * scale).round() * (height * scale).round();
            let radius = (3.5f32).min(height / 2.0) * scale;
            assert!(filled < whole && filled > whole - 2.0 * 7.0 * scale * radius * 0.4, "{scale} {height}: {filled}/{whole}");
        }
    }
}
