//! İlk kurulum ve güncelleme önerisi: üstte beliren bildirim ve ayarlardaki satır.

use egui::{Align2, CornerRadius, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use super::region;
use super::widgets::*;
use crate::app::{Action, App, Repair};
use crate::fonts;
use crate::icons;
use crate::theme::colors;

/// Bildirimin genişliği; dar pencerede daralır.
const WIDTH: f32 = 620.0;

impl App {
    /// Durumu anlatan yazı ve varsa düğmenin adı.
    fn repair_text(&self) -> (String, Option<&'static str>) {
        let version = self.mending.version.as_deref();
        match &self.mending.state {
            Repair::Idle => {
                ("Şarkıların adresini yt-dlp adlı açık kaynak program bulur.".into(), Some("Güncelleme ara"))
            }
            Repair::Looking => ("Yeni sürüm var mı diye bakılıyor…".into(), None),
            Repair::Current => {
                (format!("yt-dlp {} kurulu, en yenisi bu.", version.unwrap_or_default()), Some("Yeniden bak"))
            }
            Repair::Found(release) => {
                let size = release.megabytes();
                (format!("yt-dlp {} çıkmış, {size} MB inecek.", release.version), Some("Güncelle"))
            }
            Repair::Working(progress) => {
                let names: Vec<_> = self.mending.missing.iter().map(|tool| tool.name()).collect();
                let text = match (progress.megabytes(), progress.percent()) {
                    (0, _) => "Hazırlanıyor…".into(),
                    (_, 100) => "Kuruluyor…".into(),
                    (_, percent) if names.is_empty() => format!("İndiriliyor, %{percent}"),
                    (size, percent) => {
                        format!("{} iniyor ({size} MB), %{percent}. Yalnızca bir kez gerekiyor.", names.join(" ve "))
                    }
                };
                (text, None)
            }
            Repair::Failed(e) => (e.clone(), Some("Yeniden dene")),
        }
    }

    pub(super) fn repair_row(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let c = colors();
        let (text, button) = self.repair_text();
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::hover());
        let mut width = row.width();
        if let Some(name) = button {
            let (clicked, taken) = outlined(ui, row.right_center(), Align2::RIGHT_CENTER, name);
            width -= taken + 16.0;
            if clicked {
                actions.push(Action::Update);
            }
        }
        let title = line(ui, "Şarkı bulucu", fonts::bold(14.5), c.text, width);
        let text = wrapped(ui, &text, fonts::regular(13.0), c.muted, width);
        let height = title.size().y + 3.0 + text.size().y;
        let min = pos2(row.left(), row.center().y - height / 2.0);
        ui.painter().galley(min, title.clone(), c.text);
        ui.painter().galley(min + vec2(0.0, title.size().y + 3.0), text, c.muted);
    }

    /// Şarkılar açılmaz ya da yavaşlarsa beliren bildirim.
    pub(super) fn repair_notice(&self, ui: &mut Ui, area: Rect, actions: &mut Vec<Action>) {
        if !self.mending.notice {
            return;
        }
        let c = colors();
        let size = vec2(WIDTH.min(area.width() - 48.0), 68.0);
        let rect = Rect::from_min_size(pos2(area.center().x - size.x / 2.0, area.top() + 10.0), size);
        region(ui, "repair", rect, |ui| {
            ui.interact(rect, ui.scope_id().with("body"), Sense::click()); // altına tıklanmasın
            let round = CornerRadius::same(10);
            ui.painter().rect_filled(rect, round, c.raised);
            ui.painter().rect_stroke(rect, round, Stroke::new(1.0, c.over(50)), StrokeKind::Inside);
            let close = Rect::from_center_size(rect.right_center() - vec2(28.0, 0.0), vec2(32.0, 32.0));
            if small_icon(ui, "close", icons::CLOSE, close, "Sonra", c.text) {
                actions.push(Action::HideRepair);
            }
            let (about, button) = self.repair_text();
            let mut right = close.left() - 8.0;
            if let Some(name) = button {
                let center = pos2(right - 54.0, rect.center().y);
                let button = Rect::from_center_size(center, vec2(108.0, 36.0));
                right = button.left() - 14.0;
                if chip(ui, button, name, true) {
                    actions.push(Action::Update);
                }
            }
            let left = rect.left() + 20.0;
            let title = match (&self.mending.state, self.mending.missing.is_empty()) {
                (_, true) => "YouTube bir şey değiştirmiş olabilir",
                (Repair::Failed(_), _) => "Şarkılar için gereken hazırlık yarım kaldı",
                _ => "Şarkılar için hazırlık yapılıyor",
            };
            let title = line(ui, title, fonts::bold(14.5), c.text, right - left);
            ui.painter().galley(pos2(left, rect.center().y - 20.0), title, c.text);
            let about = line(ui, &about, fonts::regular(13.0), c.muted, right - left);
            ui.painter().galley(pos2(left, rect.center().y + 2.0), about, c.muted);
            if let Repair::Working(progress) = &self.mending.state {
                let share = progress.share();
                let min = pos2(rect.left() + 10.0, rect.bottom() - 4.0);
                let bar = Rect::from_min_size(min, vec2((rect.width() - 20.0) * share, 2.0));
                ui.painter().rect_filled(bar, CornerRadius::ZERO, c.accent);
            }
        });
    }
}
