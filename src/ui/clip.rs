//! Oynatıcı sayfasında klip: "Şarkı / Video" düğmesi ve görüntünün çerçevesi.
//!
//! Görüntüyü biz çizmiyoruz; burada yalnızca yerini ayırıyoruz (`Clip::place`). Klip gelene kadar
//! ya da gelemeyince o yerde ne göründüğü de bu dosyada.

use std::time::Duration;

use egui::{
    Align2, Color32, Context, CornerRadius, CursorIcon, Id, Order, Pos2, Rect, Sense, Stroke, StrokeKind,
    Ui, pos2, vec2,
};

use super::player::big_thumb;
use super::widgets::*;
use crate::api::Track;
use crate::app::{Action, App, Lazy};
use crate::theme::colors;
use crate::video::{NO_VIDEO, Status};
use crate::{fonts, icons};

/// Klibin üstünde kalacak bir yer. Klip kendi penceresinde, hep en üstte; orada delik açıyor.
/// Menü ve ipucu gibi egui'nin kendi pencerelerini `above` zaten buluyor.
pub(super) fn keep_above(ui: &Ui, rect: Rect) {
    let kept = Id::unique("above the clip");
    ui.ctx().data_mut(|data| data.get_temp_mut_or_default::<Vec<Rect>>(kept).push(rect));
}

/// Bu karede klibin üstünde duran her şey.
pub(super) fn above(ctx: &Context) -> Vec<Rect> {
    let kept = Id::unique("above the clip");
    let mut all = ctx.data_mut(|data| data.remove_temp::<Vec<Rect>>(kept)).unwrap_or_default();
    ctx.memory(|memory| {
        let layers = memory.areas().visible_layer_ids();
        let over = layers.iter().filter(|layer| layer.order > Order::Middle);
        all.extend(over.filter_map(|layer| memory.area_rect(layer.id)).map(|rect| rect.expand(1.0)));
    });
    all.sort_by(|a, b| a.min.x.total_cmp(&b.min.x).then(a.min.y.total_cmp(&b.min.y)));
    // Egui önceki karenin pencerelerini de sayıyor: kapanan menünün deliği bir kare daha sürer.
    let before = Id::unique("above the clip before");
    let same = ctx.data_mut(|data| {
        let before = data.get_temp_mut_or_default::<Vec<Rect>>(before);
        std::mem::replace(before, all.clone()) == all
    });
    if !same {
        ctx.request_repaint();
    }
    all
}

impl App {
    /// `area`: sayfanın klibe kalan yeri, `top`: üstteki düğmenin payı.
    pub(super) fn clip_view(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        top: f32,
        track: &Track,
        liked: Option<f32>,
        actions: &mut Vec<Action>,
    ) {
        // Sağda sıra ve sözler varsa arada boşluk kalsın.
        let gap = if self.clip.theater { 0.0 } else { 48.0 };
        let free = Rect::from_min_max(area.min + vec2(0.0, top), area.max - vec2(gap, 0.0));
        let width = free.width().max(160.0);
        let height = (width * 9.0 / 16.0).min(free.height() - 40.0).max(90.0).floor();
        let center = pos2(free.center().x.round(), free.center().y.round());
        let frame = Rect::from_center_size(center, vec2((height * 16.0 / 9.0).floor(), height));
        self.clip.place = Some(frame);

        let c = colors();
        let round = CornerRadius::same(12);
        ui.painter().rect_filled(frame, round, Color32::from_rgb(13, 13, 15));
        ui.painter().rect_stroke(frame, round, Stroke::new(1.0, c.over(22)), StrokeKind::Inside);

        let status = self.clip.player.status();
        let trouble = match (&self.clip.found, status) {
            (Lazy::Missing(why), _) => Some(why.as_str()),
            (Lazy::Ready(_), Status::Failed) => Some("Video oynatılamadı"),
            _ => None,
        };
        let mut retried = false;
        if let Some(why) = trouble {
            let text = center - vec2(0.0, 14.0);
            ui.painter().text(text, Align2::CENTER_CENTER, why, fonts::regular(14.0), c.muted);
            let again = Rect::from_center_size(center + vec2(0.0, 20.0), vec2(124.0, 32.0));
            let button = ui.interact(again, ui.scope_id().with("retry_video"), Sense::click());
            let back = c.over(if button.hovered() { 34 } else { 20 });
            ui.painter().rect_filled(again, CornerRadius::same(16), back);
            let text = again.center();
            ui.painter().text(text, Align2::CENTER_CENTER, "Tekrar dene", fonts::bold(13.0), c.text);
            if button.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                retried = true;
                actions.push(Action::RetryVideo);
            }
        } else if !matches!(self.clip.found, Lazy::Ready(_)) || status != Status::Ready {
            spinner(ui, center - vec2(0.0, 12.0), 26.0, c.accent);
            let text = center + vec2(0.0, 18.0);
            ui.painter().text(text, Align2::CENTER_CENTER, "Video yükleniyor…", fonts::regular(13.0), c.muted);
            ui.ctx().request_repaint_after(Duration::from_millis(120));
        } else if self.dialog.is_some() {
            // Açılan pencere klibi bir süreliğine gizledi; siyah kutu yerine kapak görünsün.
            let cover = Rect::from_center_size(center, vec2(height, height));
            kit!(self, actions).cover(ui, track.thumb.as_deref(), cover);
        }

        // Tıklama alanı düğmeden sonra tanımlanır ki "Tekrar dene" tıklamasını çalmasın.
        let button = ui.interact(frame, ui.scope_id().with("video"), Sense::click());
        if button.on_hover_cursor(CursorIcon::PointingHand).clicked() && !retried {
            actions.push(Action::Toggle);
        }
        if let Some(t) = liked.filter(|_| status != Status::Ready) {
            big_thumb(ui, frame, t);
        }
    }
}

/// Oynatıcı sayfasında Şarkı / Video geçiş kapsülü ve geniş ekran (tiyatro) düğmesi.
pub(super) fn mode_bar(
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
            resp.on_hover_text(NO_VIDEO);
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
