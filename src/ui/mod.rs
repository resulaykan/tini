//! Çizim. Buradaki kod durumu okur, ne yapılacağını `Action` olarak döner.
//!
//! Bu dosyada pencerenin iskeleti var: üst çubuk, sol menü, arkadaki ışık. Sayfalar,
//! oynatıcı ve ayar penceresi kendi dosyalarında.

use std::time::{Duration, Instant};

use egui::epaint::Vertex;
use egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, Id, Key, Mesh, Modifiers, PointerButton,
    Popup, Rect, ResizeDirection, RichText, ScrollArea, Sense, Shape, Stroke, StrokeKind, Ui,
    ViewportCommand, pos2, vec2,
};

/// Yalnızca gereken alanları ödünç alır; `&mut self` alan bir metot hepsini kilitlerdi.
macro_rules! kit {
    ($app:ident, $actions:expr) => {
        $crate::ui::widgets::Kit {
            covers: &mut $app.covers,
            actions: $actions,
            playing: $app.current.and_then(|i| $app.queue.get(i)).map(|track| track.id.as_str()),
            phase: &$app.phase,
            hovered: None,
            tint: None,
            item_tint: None,
            play_all: false,
        }
    };
}

mod alarm;
mod dialogs;
mod lyrics;
mod pages;
mod player;
mod search;
mod repair;
mod settings;
mod stats;
#[cfg(all(test, windows))]
mod tests;
pub mod tray;
mod widgets;

pub use stats::duration;

use crate::app::{Account, Action, App, Body, Panel, Phase, Section};
use crate::feed::Target;
use crate::fonts;
use crate::icons::{self, Icon};
use crate::settings::Settings;
use crate::theme::{self, colors};
use widgets::*;

/// Alttaki kısa bildirimin ekranda kaldığı süre.
pub const TOAST: Duration = Duration::from_millis(2600);

const TOP: f32 = 64.0;
const PLAYER: f32 = 72.0;
const SIDEBAR: f32 = 240.0;
const SMALL_SIDEBAR: f32 = 72.0;
const PADDING: f32 = 32.0;
/// Sayfanın sonuna bu kadar kalınca devamı istenir.
const FEED_AHEAD: f32 = 900.0;
const CLOSE: Color32 = Color32::from_rgb(0xC4, 0x2B, 0x1C);

/// Yalnızca görünüşle ilgili, kareler arasında taşınan şeyler.
#[derive(Default)]
pub struct Look {
    /// Üstteki ışığın şu anki rengi.
    glow: [f32; 3],
    /// O renk hangi temada seçilmişti?
    dark: bool,
    /// Açık sayfanın numarası ve kapağından çıkan renk.
    page_tint: Option<(u64, Color32)>,
    track_tint: Option<Color32>,
    /// Farenin üstünde durduğu şarkı ve ne zamandır orada olduğu.
    hovered: Option<(String, Instant)>,
    /// Sıra listesinin en son kaydırıldığı şarkı.
    scrolled_to: Option<usize>,
    /// En son beğenilen şarkı ve ne zaman; animasyonu için.
    pub(crate) liked: Option<(String, Instant)>,
    follow: lyrics::Follow,
    /// Ses görselleştiricinin çubukları.
    spectrum: crate::spectrum::Spectrum,
    /// Görselleştirici çubuklarının yuvarlak uçları.
    bar_ends: Option<egui::TextureHandle>,
    dropdown: search::Dropdown,
}

impl Look {
    /// Çalan şarkının yalnızca yeri değişti; liste ona doğru kaymasın.
    pub(crate) fn keep_scroll(&mut self, current: Option<usize>) {
        self.scrolled_to = current;
    }
}

impl App {
    pub(crate) fn draw(&mut self, ui: &mut Ui) -> Vec<Action> {
        theme::choose(ui.ctx(), &self.settings);
        self.look.dropdown.rect = None;
        #[cfg(target_os = "macos")]
        {
            self.video_rect = None;
        }
        let mut actions = Vec::new();
        self.shortcuts(ui, &mut actions);

        let window = ui.max_rect();
        self.move_glow(ui);
        self.paint_glow(ui, window);

        let ctx = ui.ctx().clone();
        let animate = |name: &str, on, time| ctx.animate_bool_with_time(Id::unique(name), on, time);
        let bar = (PLAYER * animate("bar", self.current.is_some(), 0.18)).round();
        let wide = animate("sidebar", !self.settings.small_sidebar, 0.12);
        let sidebar = egui::lerp(SMALL_SIDEBAR..=SIDEBAR, wide).round();
        let page = egui::emath::easing::cubic_out(animate("page", self.player_page, 0.24));

        let (top, rest) = window.split_top_bottom_at_y(window.top() + TOP);
        let (middle, _) = rest.split_top_bottom_at_y(rest.bottom() - bar);
        region(ui, "top", top, |ui| self.top_bar(ui, &mut actions));
        if page < 1.0 {
            let (left, main) = middle.split_left_right_at_x(middle.left() + sidebar);
            region(ui, "sidebar", left, |ui| self.sidebar(ui, &mut actions));
            let main = Rect::from_x_y_ranges(
                main.left() + PADDING..=main.right() - PADDING + GUTTER,
                main.y_range(),
            );
            region(ui, "main", main, |ui| self.page_view(ui, &mut actions));
        }
        if page > 0.0 {
            let moved = middle.translate(vec2(0.0, (middle.height() * (1.0 - page)).round()));
            region(ui, "player page", moved, |ui| {
                ui.painter().rect_filled(moved, CornerRadius::ZERO, colors().background);
                self.paint_glow(ui, window);
                self.player_page_view(ui, &mut actions);
            });
        }
        if bar > 0.0 {
            // İlerleme çizgisi çubuğun üst kenarında; tutması kolay olsun diye biraz taşıyor.
            let min = pos2(window.left(), rest.bottom() - bar - player::GRIP);
            let area = Rect::from_min_max(min, window.max);
            region(ui, "player", area, |ui| self.player_bar(ui, &mut actions));
        }
        self.notices(ui, middle, &mut actions);
        self.toast_view(ui, middle);
        window_edges(ui, window);
        self.dialog_view(ui, &mut actions);

        #[cfg(target_os = "macos")]
        {
            let cutout = self.look.dropdown.rect.filter(|_| self.look.dropdown.open);
            let can_show = self.video_mode
                && self.player_page
                && page >= 0.99
                && self.dialog.is_none()
                && !Popup::is_any_open(ui.ctx());
            self.sync_video(can_show, cutout);
            if can_show && self.video_player.status() != crate::video::Status::Ready {
                ui.ctx().request_repaint_after(Duration::from_millis(120));
            }
        }

        if self.phase == Phase::Playing {
            // Süre göstergesi için saniyede 2 kare yeter; arkada duruyorsa 1 kare.
            let wait = if ui.input(|i| i.focused) { 500 } else { 1000 };
            ui.ctx().request_repaint_after(Duration::from_millis(wait));
        }
        actions
    }

    fn shortcuts(&mut self, ui: &Ui, actions: &mut Vec<Action>) {
        let typing = ui.ctx().memory(|m| m.focused().is_some());
        let menu = Popup::is_any_open(ui.ctx());
        // Sitedeki tek harflik kısayollar; yazı yazarken ya da pencere açıkken çalışmazlar.
        if !typing && !menu && self.dialog.is_none() {
            self.letter_shortcuts(ui, actions);
        }
        ui.ctx().input_mut(|input| {
            if input.consume_key(Modifiers::CTRL, Key::F) {
                self.focus_search = true;
            }
            if input.consume_key(Modifiers::CTRL, Key::ArrowRight) {
                actions.push(Action::Next);
            }
            if input.consume_key(Modifiers::CTRL, Key::ArrowLeft) {
                actions.push(Action::Previous);
            }
            if !typing && input.consume_key(Modifiers::NONE, Key::Space) {
                actions.push(Action::Toggle);
            }
            let escape = !typing && !menu && input.consume_key(Modifiers::NONE, Key::Escape);
            // Farenin yan tuşu tarayıcıdaki gibi geri götürsün.
            if escape || input.pointer.button_pressed(PointerButton::Extra1) {
                actions.push(Action::Back);
            }
        });
    }

    fn letter_shortcuts(&mut self, ui: &Ui, actions: &mut Vec<Action>) {
        let pressed = |key| ui.ctx().input_mut(|input| input.consume_key(Modifiers::NONE, key));
        self.focus_search |= pressed(Key::Slash);
        let simple = [
            (Key::J, Action::Next),
            (Key::K, Action::Previous),
            (Key::M, Action::Mute),
            (Key::S, Action::Shuffle),
            (Key::Q, Action::PlayerPage(!self.player_page)),
        ];
        actions.extend(simple.into_iter().filter(|(key, _)| pressed(*key)).map(|(_, action)| action));
        #[cfg(target_os = "macos")]
        if self.player_page
            && pressed(Key::V)
            && (self.video_mode || self.video_availability == crate::video::Availability::Available)
        {
            actions.push(Action::VideoMode(!self.video_mode));
        }
        if pressed(Key::R) {
            let repeat = self.settings.repeat.next();
            actions.push(Action::Change(Settings { repeat, ..self.settings.clone() }));
        }
        for (key, step) in [(Key::H, -10.0), (Key::L, 10.0)] {
            if pressed(key) {
                actions.push(Action::Seek((self.position() + step).max(0.0)));
            }
        }
    }

    /// Işığı, açık sayfanın ya da çalan şarkının rengine yavaşça götürür.
    fn move_glow(&mut self, ui: &Ui) {
        let c = colors();
        let page = self.look.page_tint.map(|(_, tint)| tint).filter(|_| !self.player_page);
        let tint = page.or(self.look.track_tint).filter(|_| self.settings.glow);
        let [r, g, b, _] = c.background.to_array().map(f32::from);
        let target = tint.map_or([r, g, b], |tint| theme::glow(tint, c.dark));
        if self.look.dark != c.dark {
            (self.look.dark, self.look.glow) = (c.dark, target);
        }
        let step = 1.0 - (-5.0 * ui.input(|i| i.stable_dt).min(0.1)).exp();
        for (now, target) in self.look.glow.iter_mut().zip(target) {
            let distance = target - *now;
            if distance.abs() < 0.5 {
                *now = target;
            } else {
                *now += distance * step;
                ui.ctx().request_repaint();
            }
        }
    }

    /// Pencerenin üst yarısında, aşağı doğru zemine karışan ışık.
    fn paint_glow(&self, ui: &Ui, window: Rect) {
        let background = colors().background;
        let [r, g, b] = self.look.glow.map(|part| part.round() as u8);
        let color = Color32::from_rgb(r, g, b);
        if color == background {
            return;
        }
        let height = (window.height() * 0.6).round();
        let area = Rect::from_min_size(window.min, vec2(window.width(), height));
        let corners = [
            (area.left_top(), color),
            (area.right_top(), color),
            (area.left_bottom(), background),
            (area.right_bottom(), background),
        ];
        let vertex = |(pos, color)| Vertex { pos, uv: egui::epaint::WHITE_UV, color };
        let mesh = Mesh {
            vertices: corners.map(vertex).into(),
            indices: vec![0, 1, 2, 2, 1, 3],
            ..Mesh::default()
        };
        ui.painter().add(Shape::mesh(mesh));
    }

    fn top_bar(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let c = colors();
        let bar = ui.max_rect();
        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        let handle = ui.interact(bar, ui.scope_id().with("drag"), Sense::click_and_drag());
        if handle.double_clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        } else if handle.drag_started() {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }

        let y = bar.center().y;
        let square = |x: f32, size: f32| Rect::from_center_size(pos2(bar.left() + x, y), vec2(size, size));
        if small_icon(ui, "menu", icons::MENU, square(36.0, 40.0), "Menüyü daralt", c.text) {
            let small_sidebar = !self.settings.small_sidebar;
            actions.push(Action::Change(Settings { small_sidebar, ..self.settings.clone() }));
        }
        let brand = Rect::from_min_max(pos2(bar.left() + 64.0, y - 18.0), pos2(bar.left() + 150.0, y + 18.0));
        let brand_btn = ui
            .interact(brand, ui.scope_id().with("brand_home"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Ana sayfa");
        logo(ui, pos2(bar.left() + 82.0, y), 13.0);
        let name = pos2(bar.left() + 102.0, y - 1.0);
        ui.painter().text(name, Align2::LEFT_CENTER, "Tını", fonts::bold(20.0), c.text);
        if brand_btn.clicked() {
            actions.push(Action::Go(Section::Home));
        }

        if (self.pages.len() > 1 || self.player_page)
            && small_icon(ui, "back", icons::BACK, square(SIDEBAR + 6.0, 36.0), "Geri", c.text)
        {
            actions.push(Action::Back);
        }

        let buttons = [
            (icons::CLOSE, ViewportCommand::Close, CLOSE),
            (
                if maximized { icons::RESTORE } else { icons::MAXIMIZE },
                ViewportCommand::Maximized(!maximized),
                c.over(26),
            ),
            (icons::MINIMIZE, ViewportCommand::Minimized(true), c.over(26)),
        ];
        for (i, (icon, command, fill)) in buttons.into_iter().enumerate() {
            let right = bar.right() - 46.0 * i as f32;
            let rect = Rect::from_min_max(pos2(right - 46.0, bar.top()), pos2(right, bar.top() + 32.0));
            let button = ui.interact(rect, ui.scope_id().with(("window", i)), Sense::click());
            let mut color = c.text;
            if button.hovered() {
                ui.painter().rect_filled(rect, CornerRadius::ZERO, fill);
                color = if i == 0 { Color32::WHITE } else { color };
            }
            icons::paint(ui, icon, rect.center(), 16.0, color);
            if button.clicked() {
                ui.ctx().send_viewport_cmd(command);
            }
        }

        let account = bar.width() - 3.0 * 46.0 - 32.0;
        let left = self.account_button(ui, square(account, 34.0), actions);
        let gear = Rect::from_center_size(pos2(left - 28.0, y), vec2(36.0, 36.0));
        if small_icon(ui, "settings", icons::SETTINGS, gear, "Ayarlar", c.text) {
            actions.push(Action::Dialog(Some(Panel::Look)));
        }

        let left = bar.left() + SIDEBAR + PADDING;
        let width = (gear.left() - 16.0 - left).min(480.0);
        let search = Rect::from_min_size(pos2(left, y - 20.0), vec2(width, 40.0));
        self.search_box(ui, search, actions);
    }

    /// Sağ üstteki fotoğraf ya da "Oturum aç" düğmesi. Sol kenarının yerini döner.
    fn account_button(&mut self, ui: &mut Ui, rect: Rect, actions: &mut Vec<Action>) -> f32 {
        let c = colors();
        match self.account {
            Account::SignedIn => {}
            Account::SigningIn => {
                spinner(ui, rect.center(), 20.0, c.text);
                return rect.left();
            }
            Account::SignedOut => {
                let (clicked, width) = outlined(ui, rect.right_center(), Align2::RIGHT_CENTER, "Oturum aç");
                if clicked {
                    actions.push(Action::SignIn);
                }
                return rect.right() - width;
            }
        }
        let button = ui.interact(rect, ui.scope_id().with("account"), Sense::click());
        let button = button.on_hover_cursor(CursorIcon::PointingHand);
        let premium = self.premium() == Some(true);
        let profile = self.profile.clone().unwrap_or_default();
        let mut kit = kit!(self, actions);
        avatar(ui, &mut kit, &profile.name, profile.photo.as_deref(), rect);
        Popup::menu(&button).show(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let (rect, _) = ui.allocate_exact_size(vec2(280.0, 88.0), Sense::hover());
            let photo = Rect::from_min_size(rect.min + vec2(14.0, 18.0), vec2(48.0, 48.0));
            avatar(ui, &mut kit, &profile.name, profile.photo.as_deref(), photo);
            let left = photo.right() + 14.0;
            let badge = if premium { 78.0 } else { 0.0 };
            let name = line(ui, &profile.name, fonts::bold(15.5), c.text, rect.right() - left - badge);
            let end = left + name.size().x;
            ui.painter().galley(pos2(left, rect.top() + 21.0), name, c.text);
            if premium {
                premium_badge(ui, pos2(end + 8.0, rect.top() + 32.0), Align2::LEFT_CENTER);
            }
            let about = if profile.handle.is_empty() { "Google hesabı" } else { &profile.handle };
            let about = line(ui, about, fonts::regular(13.5), c.muted, rect.right() - left - 8.0);
            ui.painter().galley(pos2(left, rect.top() + 43.0), about, c.muted);
            divider(ui, 280.0);
            if menu_item(ui, icons::HISTORY, "Geçmiş") {
                kit.actions.push(Action::Go(Section::History));
            }
            if menu_item(ui, icons::SETTINGS, "Ayarlar") {
                kit.actions.push(Action::Dialog(Some(Panel::Look)));
            }
            if menu_item(ui, icons::SIGN_OUT, "Çıkış yap") {
                kit.actions.push(Action::SignOut);
            }
        });
        rect.left()
    }

    fn sidebar(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let c = colors();
        let area = ui.max_rect();
        let small = area.width() < (SIDEBAR + SMALL_SIDEBAR) / 2.0;
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.add_space(8.0);
        let sections = [
            (Section::Home, "Ana sayfa", icons::HOME, icons::HOME_ON),
            (Section::Explore, "Keşfet", icons::EXPLORE, icons::EXPLORE_ON),
            (Section::Library, "Kitaplık", icons::LIBRARY, icons::LIBRARY_ON),
            (Section::Stats, "İstatistik", icons::STATS, icons::STATS_ON),
        ];
        let now = self.section();
        for (section, name, icon, icon_on) in sections {
            let size = vec2(area.width(), if small { 66.0 } else { 48.0 });
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let ground = rect.shrink2(vec2(if small { 4.0 } else { 8.0 }, 1.0));
            let item = ui.interact(ground, ui.scope_id().with(name), Sense::click());
            let active = now == Some(section);
            hover_ground(ui, ground, &item, active, 8);
            let center = if small { rect.center() - vec2(0.0, 9.0) } else { pos2(rect.left() + 36.0, rect.center().y + BESIDE) };
            icons::paint(ui, if active { icon_on } else { icon }, center, 22.0, c.text);
            if small {
                let at = rect.center() + vec2(0.0, 17.0);
                ui.painter().text(at, Align2::CENTER_CENTER, name, fonts::regular(10.5), c.text);
            } else {
                let font = if active { fonts::bold(15.0) } else { fonts::regular(15.0) };
                let at = pos2(rect.left() + 68.0, rect.center().y);
                ui.painter().text(at, Align2::LEFT_CENTER, name, font, c.text);
            }
            if item.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                actions.push(Action::Go(section));
            }
        }
        if small {
            return;
        }
        ui.add_space(14.0);
        let inside = Rect::from_min_max(ui.cursor().min + vec2(20.0, 0.0), area.max - vec2(16.0, 0.0));
        ui.painter().hline(inside.x_range(), inside.top(), Stroke::new(1.0, c.over(26)));
        ui.add_space(14.0);

        let inside = Rect::from_min_max(ui.cursor().min + vec2(24.0, 0.0), area.max - vec2(20.0, 0.0));
        if let Some(error) = &self.library_error {
            let text = wrapped(ui, error, fonts::regular(13.0), c.error, inside.width());
            let height = text.size().y;
            ui.painter().galley(inside.min, text, c.error);
            ui.add_space(height + 12.0);
        }
        let inside = Rect::from_min_max(pos2(inside.left(), ui.cursor().top()), inside.max);
        match self.account {
            Account::SignedOut => region(ui, "sign in", inside, |ui| {
                let why = "Listelerini, önerilerini ve Premium ses kalitesini görmek için oturum aç.";
                ui.label(RichText::new(why).font(fonts::regular(13.5)).color(c.muted));
                ui.add_space(14.0);
                if primary_button(ui, "Oturum aç") {
                    actions.push(Action::SignIn);
                }
                #[cfg(target_os = "macos")]
                if crate::brave::is_installed() {
                    ui.add_space(10.0);
                    if outlined(ui, ui.cursor().min, Align2::LEFT_TOP, "Brave ile giriş").0 {
                        actions.push(Action::SignInWithBrave);
                    }
                }
            }),
            Account::SigningIn => region(ui, "signing in", inside, |ui| {
                #[cfg(target_os = "macos")]
                let text = "Açılan pencerede girişi tamamla. Brave ile giriyorsan sorulan izinleri ver.";
                #[cfg(not(target_os = "macos"))]
                let text = "Açılan pencerede Google hesabınla giriş yap.";
                ui.label(RichText::new(text).font(fonts::regular(13.5)).color(c.muted));
            }),
            Account::SignedIn => {
                let top = ui.cursor().min;
                let button = Rect::from_min_size(top + vec2(20.0, 0.0), vec2(area.width() - 40.0, 38.0));
                if wide_button(ui, button, icons::ADD, "Yeni oynatma listesi") {
                    actions.push(Action::NewList(None));
                }
                let list = Rect::from_min_max(pos2(area.left(), button.bottom() + 12.0), area.max);
                region(ui, "playlists", list, |ui| self.playlist_rows(ui, actions));
            }
        }
    }

    fn playlist_rows(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let c = colors();
        let open = match &self.pages.last().expect("ana sayfa hep açık").body {
            Body::List { list, .. } => Some(list.id.as_str()),
            _ => None,
        };
        ui.spacing_mut().item_spacing.y = 0.0;
        let count = if self.library_loading && self.playlists.is_empty() { 6 } else { self.playlists.len() };
        ScrollArea::vertical().auto_shrink(false).show_rows(ui, 54.0, count, |ui, range| {
            for i in range {
                let size = vec2(ui.available_width(), 54.0);
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                let Some(list) = self.playlists.get(i) else {
                    let min = rect.min + vec2(24.0, 12.0);
                    skeleton(ui, Rect::from_min_size(min, vec2(130.0, 11.0)), 5, i);
                    skeleton(ui, Rect::from_min_size(min + vec2(0.0, 19.0), vec2(80.0, 9.0)), 4, i);
                    continue;
                };
                let ground = rect.shrink2(vec2(8.0, 1.0));
                let row = ui.interact(ground, ui.scope_id().with(&list.id), Sense::click());
                hover_ground(ui, ground, &row, open == Some(&list.id), 8);
                let center = pos2(rect.right() - 32.0, rect.center().y);
                let button = Rect::from_center_size(center, vec2(32.0, 32.0));
                let play = ui.interact(button, ui.scope_id().with((&list.id, "play")), Sense::click());
                let pointed = ui.rect_contains_pointer(ground);
                let left = rect.left() + 24.0;
                let width = rect.width() - 24.0 - if pointed { 56.0 } else { 20.0 };
                let title = line(ui, &list.title, fonts::bold(14.0), c.text, width);
                ui.painter().galley(pos2(left, rect.top() + 9.0), title, c.text);
                // "Oynatma listesi • Deneme • 12 şarkı" dar menüde sığmıyor; ilk satırı yeter.
                let about = list.subtitle.lines().next().unwrap_or_default();
                let about = line(ui, about, fonts::regular(12.5), c.muted, width);
                ui.painter().galley(pos2(left, rect.top() + 29.0), about, c.muted);
                if pointed {
                    ui.painter().circle_filled(center, 16.0, c.text);
                    icons::paint(ui, icons::PLAY, center, 20.0, c.inverse());
                }
                Popup::context_menu(&row).show(|ui| list_menu(ui, list, None, actions));
                if play.clicked() {
                    actions.push(Action::PlayList { list: list.clone(), shuffle: false });
                } else if row.clicked() {
                    actions.push(Action::Open(Target::List(list.clone())));
                }
            }
        });
    }

    fn toast_view(&mut self, ui: &Ui, area: Rect) {
        let c = colors();
        let Some((text, since)) = &self.toast else { return };
        if since.elapsed() >= TOAST {
            self.toast = None;
            return;
        }
        let text = line(ui, text, fonts::regular(14.0), c.inverse(), area.width() - 80.0);
        let size = text.size() + vec2(32.0, 24.0);
        let rect = Rect::from_min_size(area.left_bottom() + vec2(24.0, -24.0 - size.y), size);
        ui.painter().rect_filled(rect, CornerRadius::same(6), c.text);
        ui.painter().galley(rect.min + vec2(16.0, 12.0), text, c.inverse());
    }
}

/// Menünün genişliğindeki yuvarlak düğme.
fn wide_button(ui: &Ui, rect: Rect, icon: Icon, text: &str) -> bool {
    let c = colors();
    let button = ui.interact(rect, ui.scope_id().with(text), Sense::click());
    let alpha = if button.hovered() { 44 } else { 26 };
    ui.painter().rect_filled(rect, CornerRadius::same(19), c.over(alpha));
    let text = line(ui, text, fonts::bold(13.5), c.text, rect.width() - 50.0);
    let left = rect.center().x - (text.size().x + 24.0) / 2.0;
    let at = pos2(left + 7.0, rect.center().y + BESIDE);
    icons::paint(ui, icon, at, 16.0, c.text);
    ui.painter().galley(pos2(left + 24.0, rect.center().y - text.size().y / 2.0), text, c.text);
    button.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// Amblem: kırmızı yuvarlakta üç ses çubuğu, uygulama simgesindekiyle aynı.
fn logo(ui: &Ui, center: egui::Pos2, radius: f32) {
    ui.painter().circle_filled(center, radius, colors().accent);
    for (x, half) in [(-0.38, 0.28), (0.0, 0.5), (0.38, 0.38)] {
        let size = vec2(radius * 0.2, radius * half * 2.0);
        let bar = Rect::from_center_size(center + vec2(x * radius, 0.0), size);
        ui.painter().rect_filled(bar, CornerRadius::same(1), Color32::WHITE);
    }
}

/// Hesabın fotoğrafı; gelene kadar adının baş harfi.
fn avatar(ui: &Ui, kit: &mut Kit<'_>, name: &str, photo: Option<&str>, rect: Rect) {
    let c = colors();
    ui.painter().circle_filled(rect.center(), rect.width() / 2.0, c.over(40));
    let letter = name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    let font = fonts::bold(rect.width() * 0.46);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, letter, font, c.text);
    if photo.is_some() {
        kit.picture(ui, photo, rect, true);
    }
}

fn premium_badge(ui: &Ui, at: egui::Pos2, align: Align2) {
    let c = colors();
    let text = line(ui, "Premium", fonts::bold(11.5), Color32::WHITE, 100.0);
    let rect = align.anchor_size(at, text.size() + vec2(14.0, 5.0));
    ui.painter().rect_filled(rect, CornerRadius::same(9), c.accent);
    ui.painter().galley(rect.min + vec2(7.0, 2.5), text, Color32::WHITE);
}

fn divider(ui: &mut Ui, width: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 13.0), Sense::hover());
    let stroke = Stroke::new(1.0, colors().over(28));
    ui.painter().hline(rect.x_range(), rect.center().y, stroke);
}

/// Başlık çubuğunu biz çizdiğimiz için kenardan boyutlandırma da bize kalıyor.
fn window_edges(ui: &Ui, window: Rect) {
    const GRIP: f32 = 5.0;
    if ui.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let border = Stroke::new(1.0, colors().over(26));
    ui.painter().rect_stroke(window, CornerRadius::ZERO, border, StrokeKind::Inside);

    let Some(at) = ui.input(|i| i.pointer.interact_pos()) else { return };
    let (left, right) = (at.x < window.left() + GRIP, at.x > window.right() - GRIP);
    let (top, bottom) = (at.y < window.top() + GRIP, at.y > window.bottom() - GRIP);
    let (direction, cursor) = match (top, bottom, left, right) {
        (true, _, true, _) => (ResizeDirection::NorthWest, CursorIcon::ResizeNwSe),
        (true, _, _, true) => (ResizeDirection::NorthEast, CursorIcon::ResizeNeSw),
        (_, true, true, _) => (ResizeDirection::SouthWest, CursorIcon::ResizeNeSw),
        (_, true, _, true) => (ResizeDirection::SouthEast, CursorIcon::ResizeNwSe),
        (true, ..) => (ResizeDirection::North, CursorIcon::ResizeVertical),
        (_, true, ..) => (ResizeDirection::South, CursorIcon::ResizeVertical),
        (_, _, true, _) => (ResizeDirection::West, CursorIcon::ResizeHorizontal),
        (_, _, _, true) => (ResizeDirection::East, CursorIcon::ResizeHorizontal),
        _ => return,
    };
    // En son eklenen alan en üstte olduğundan basışı alttaki düğme değil bu yakalar.
    let grip = Rect::from_center_size(at, vec2(1.0, 1.0));
    let grip = ui.interact(grip, ui.scope_id().with("edge"), Sense::drag()).on_hover_cursor(cursor);
    if grip.drag_started() {
        ui.ctx().send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
}
