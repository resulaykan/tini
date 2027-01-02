//! Kurulum ve güncellemeler: üstte beliren bildirimler ve ayarlardaki satırlar.

use egui::{Align2, CornerRadius, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use super::region;
use super::widgets::*;
use crate::app::{Account, Action, App, Renewal, Repair};
use crate::theme::colors;
use crate::{fonts, icons};

/// Bildirimin genişliği; dar pencerede daralır.
const WIDTH: f32 = 620.0;

impl App {
    /// Durumu anlatan yazı ve varsa düğmenin adı.
    fn repair_text(&self) -> (String, Option<&'static str>) {
        let version = self.mending.version.as_deref();
        match &self.mending.state {
            Repair::Idle if !self.mending.missing.is_empty() => {
                ("Girişsiz dinlerken gerekmiyor. Google ile giriş yapınca kendiliğinden kurulur.".into(), Some("Şimdi kur"))
            }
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
        let (text, button) = self.repair_text();
        row(ui, "Şarkı bulucu", &text, button.map(|name| (name, Action::Update)), actions);
    }

    /// Tını'nın yenisi var mı, kuruldu mu?
    pub(super) fn renewal_row(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let (text, button) = match &self.renewing.state {
            Renewal::Idle => ("Yeni sürüm çıkınca kendiliğinden iner ve kurulur.".into(), Some("Şimdi bak")),
            Renewal::Looking => ("Yeni sürüm var mı diye bakılıyor…".into(), None),
            Renewal::Current => ("En yenisi bu. Yenisi çıkınca kendiliğinden kurulur.".into(), Some("Yeniden bak")),
            Renewal::Working(progress) => (format!("Yeni sürüm iniyor, %{}", progress.percent()), None),
            Renewal::Ready(new) => (format!("{new} kuruldu, Tını yeniden başlayınca açılacak."), Some("Yeniden başlat")),
            Renewal::Failed(e) => (e.clone(), Some("Yeniden dene")),
        };
        row(ui, "Güncelleme", &text, button.map(|name| (name, Action::Renew)), actions);
    }

    /// Şarkılar açılmaz ya da yavaşlarsa, yoksa Tını'nın yenisi kurulunca beliren bildirim.
    pub(super) fn notices(&self, ui: &mut Ui, area: Rect, actions: &mut Vec<Action>) {
        if self.mending.notice {
            let (about, button) = self.repair_text();
            let title = match (&self.mending.state, self.mending.missing.is_empty()) {
                (_, true) => "YouTube bir şey değiştirmiş olabilir",
                (Repair::Failed(_), _) => "Şarkılar için gereken hazırlık yarım kaldı",
                _ if self.account == Account::SignedIn => "Hesabınla dinlemek için hazırlık yapılıyor",
                _ => "Şarkılar için hazırlık yapılıyor",
            };
            let share = match &self.mending.state {
                Repair::Working(progress) => progress.share(),
                _ => 0.0,
            };
            let button = button.map(|name| (name, Action::Update));
            notice(ui, area, title, &about, button, share, Action::HideRepair, actions);
        } else if let (true, Renewal::Ready(new)) = (self.renewing.notice, &self.renewing.state) {
            let title = format!("Tını {new} kuruldu");
            let about = "Yeniden başlayınca açılır; sıran ve şarkının yeri kalır.";
            let button = Some(("Yeniden başlat", Action::Renew));
            notice(ui, area, &title, about, button, 0.0, Action::HideRenewal, actions);
        } else if self.renewing.installed {
            let about = "Masaüstüne kısayolu kondu, indirdiğin dosyayı silebilirsin.";
            notice(ui, area, "Tını kuruldu", about, None, 0.0, Action::HideRenewal, actions);
        }
    }
}

/// Ayarlardaki satır: başlık, durum ve varsa düğme.
fn row(ui: &mut Ui, title: &str, text: &str, button: Option<(&str, Action)>, actions: &mut Vec<Action>) {
    let c = colors();
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::hover());
    let mut width = row.width();
    if let Some((name, action)) = button {
        let (clicked, taken) = outlined(ui, row.right_center(), Align2::RIGHT_CENTER, name);
        width -= taken + 16.0;
        if clicked {
            actions.push(action);
        }
    }
    let title = line(ui, title, fonts::bold(14.5), c.text, width);
    let text = wrapped(ui, text, fonts::regular(13.0), c.muted, width);
    let height = title.size().y + 3.0 + text.size().y;
    let min = pos2(row.left(), row.center().y - height / 2.0);
    ui.painter().galley(min, title.clone(), c.text);
    ui.painter().galley(min + vec2(0.0, title.size().y + 3.0), text, c.muted);
}

/// Üstte beliren bildirim. `share`: altındaki çizginin doluluğu.
#[expect(clippy::too_many_arguments)]
fn notice(
    ui: &mut Ui,
    area: Rect,
    title: &str,
    about: &str,
    button: Option<(&str, Action)>,
    share: f32,
    hide: Action,
    actions: &mut Vec<Action>,
) {
    let c = colors();
    let size = vec2(WIDTH.min(area.width() - 48.0), 68.0);
    let rect = Rect::from_min_size(pos2(area.center().x - size.x / 2.0, area.top() + 10.0), size);
    super::clip::keep_above(ui, rect);
    region(ui, "notice", rect, |ui| {
        ui.interact(rect, ui.scope_id().with("body"), Sense::click()); // altına tıklanmasın
        let round = CornerRadius::same(10);
        ui.painter().rect_filled(rect, round, c.raised);
        ui.painter().rect_stroke(rect, round, Stroke::new(1.0, c.over(50)), StrokeKind::Inside);
        let close = Rect::from_center_size(rect.right_center() - vec2(28.0, 0.0), vec2(32.0, 32.0));
        if small_icon(ui, "close", icons::CLOSE, close, "Sonra", c.text) {
            actions.push(hide);
        }
        let mut right = close.left() - 8.0;
        if let Some((name, action)) = button {
            let width = line(ui, name, fonts::bold(14.0), c.text, 200.0).size().x + 32.0;
            let width = width.max(108.0);
            let center = pos2(right - width / 2.0, rect.center().y);
            let button = Rect::from_center_size(center, vec2(width, 36.0));
            right = button.left() - 14.0;
            if chip(ui, button, name, true) {
                actions.push(action);
            }
        }
        let left = rect.left() + 20.0;
        let title = line(ui, title, fonts::bold(14.5), c.text, right - left);
        ui.painter().galley(pos2(left, rect.center().y - 20.0), title, c.text);
        let about = line(ui, about, fonts::regular(13.0), c.muted, right - left);
        ui.painter().galley(pos2(left, rect.center().y + 2.0), about, c.muted);
        let min = pos2(rect.left() + 10.0, rect.bottom() - 4.0);
        let bar = Rect::from_min_size(min, vec2((rect.width() - 20.0) * share, 2.0));
        ui.painter().rect_filled(bar, CornerRadius::ZERO, c.accent);
    });
}
