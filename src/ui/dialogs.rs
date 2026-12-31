//! Üstte açılan pencereler: listeye ekleme, liste formu, silme onayı, jenerik.

use egui::{
    Align, Align2, Color32, CornerRadius, CursorIcon, Frame, Id, Layout, Margin, Modal, Rect,
    RichText, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2, pos2, vec2,
};

use super::widgets::*;
use crate::api::{Choice, Playlist, Privacy};
use crate::app::{Action, AddTo, App, Dialog, Lazy, ListForm};
use crate::fonts;
use crate::icons;
use crate::theme::colors;

/// Başlığın yüksekliği.
const HEADER: f32 = 72.0;
pub(super) const EDGE: f32 = 28.0;

impl App {
    pub(super) fn dialog_view(&mut self, ui: &Ui, actions: &mut Vec<Action>) {
        // Form alanları doğrudan pencerenin içine yazıyor; çizerken elimize alıyoruz.
        let Some(mut dialog) = self.dialog.take() else { return };
        match &mut dialog {
            Dialog::Settings(panel) => self.settings_view(ui, *panel, actions),
            Dialog::AddTo(dialog) => self.add_to_view(ui, dialog, actions),
            Dialog::List(form) => form_view(ui, form, actions),
            Dialog::DeleteList(list) => delete_view(ui, list, actions),
            Dialog::ClearStats => clear_view(ui, actions),
            Dialog::Wake { clock } => {
                let song = self.current_track().map(|t| format!("{} – {}", t.title, t.artist));
                super::alarm::wake_view(ui, clock, &song.unwrap_or_default(), actions);
            }
            Dialog::Text { title, parts, .. } => text_view(ui, title, parts, actions),
        }
        self.dialog = Some(dialog);
    }

    fn add_to_view(&mut self, ui: &Ui, dialog: &AddTo, actions: &mut Vec<Action>) {
        let c = colors();
        let size = vec2(440.0, 520.0);
        window(ui, "add to", size, "Oynatma listesine ekle", actions, |ui, body, actions| {
            let about = line(ui, &dialog.title, fonts::regular(14.0), c.muted, body.width() - 2.0 * EDGE);
            ui.painter().galley(body.min + vec2(EDGE, -14.0), about, c.muted);
            let (list, foot) = body.split_top_bottom_at_y(body.bottom() - 72.0);
            let list = Rect::from_min_max(list.min + vec2(EDGE - 12.0, 18.0), list.max);
            let mut kit = kit!(self, actions);
            region(ui, "choices", list, |ui| {
                lazy(ui, &dialog.choices, |ui, choices| {
                    if choices.is_empty() {
                        let text = "Henüz düzenleyebileceğin bir liste yok.";
                        let text = wrapped(ui, text, fonts::regular(14.5), c.muted, list.width() - 40.0);
                        ui.painter().galley(list.center() - text.size() / 2.0, text, c.muted);
                    }
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let area = ScrollArea::vertical().auto_shrink(false);
                    area.show_rows(ui, ROW, choices.len(), |ui, range| {
                        for i in range {
                            choice_row(ui, &mut kit, i, &choices[i]);
                        }
                    });
                });
            });
            ui.painter().hline(foot.x_range(), foot.top(), Stroke::new(1.0, c.over(24)));
            region(ui, "foot", foot.shrink2(vec2(EDGE, 18.0)), |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary_button(ui, "Yeni oynatma listesi") {
                        kit.actions.push(Action::NewList(Some(dialog.what.clone())));
                    }
                });
            });
        });
    }
}

fn choice_row(ui: &mut Ui, kit: &mut Kit<'_>, index: usize, choice: &Choice) {
    let c = colors();
    let size = vec2(ui.available_width() - GUTTER, ROW);
    let (rect, row) = ui.allocate_exact_size(size, Sense::click());
    hover_ground(ui, rect, &row, false, 8);
    let cover = Rect::from_min_size(rect.min + vec2(12.0, 8.0), vec2(40.0, 40.0));
    kit.cover(ui, choice.list.thumb.as_deref(), cover);
    let left = cover.right() + 14.0;
    let width = rect.right() - left - 48.0;
    let title = line(ui, &choice.list.title, fonts::bold(14.5), c.text, width);
    ui.painter().galley(pos2(left, rect.top() + 9.0), title, c.text);
    let about = line(ui, &choice.list.subtitle, fonts::regular(13.0), c.muted, width);
    ui.painter().galley(pos2(left, rect.top() + 29.0), about, c.muted);
    if choice.contains {
        let at = pos2(rect.right() - 24.0, rect.center().y);
        icons::paint(ui, icons::CHECK, at, 20.0, c.accent);
    }
    if row.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        kit.actions.push(Action::Choose(index));
    }
}

fn form_view(ui: &Ui, form: &mut ListForm, actions: &mut Vec<Action>) {
    let c = colors();
    let title = if form.is_new() { "Yeni oynatma listesi" } else { "Listeyi düzenle" };
    window(ui, "list form", vec2(480.0, 412.0), title, actions, |ui, body, actions| {
        region(ui, "fields", body.shrink2(vec2(EDGE, 0.0)), |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            // Pencere açılınca doğrudan yazılabilsin.
            let first = ui.scope_id().with(("opened", form.number));
            let opened = ui.data(|d| d.get_temp::<bool>(first)).is_none();
            ui.data_mut(|d| d.insert_temp(first, true));
            let enter = text_field(ui, "Başlık", &mut form.fields.title, 1, opened);
            ui.add_space(14.0);
            text_field(ui, "Açıklama", &mut form.fields.about, 3, false);
            ui.add_space(16.0);
            let names = Privacy::ALL.iter().map(|(_, name)| *name);
            let now = Privacy::ALL.iter().position(|(privacy, _)| *privacy == form.fields.privacy);
            if let Some(i) = chips(ui, names, now) {
                form.fields.privacy = Privacy::ALL[i].0;
            }
            ui.add_space(12.0);
            if let Some(error) = &form.error {
                let error = line(ui, error, fonts::regular(13.5), c.error, ui.available_width());
                ui.painter().galley(ui.cursor().min, error, c.error);
            }
            let ok = match (form.sending, form.is_new()) {
                (true, _) => "Gönderiliyor…",
                (_, true) => "Oluştur",
                _ => "Kaydet",
            };
            if (footer(ui, body, ok, actions) || enter) && form.is_ready() {
                actions.push(Action::SubmitForm);
            }
        });
    });
}

fn delete_view(ui: &Ui, list: &Playlist, actions: &mut Vec<Action>) {
    let c = colors();
    let title = "Liste silinsin mi?";
    window(ui, "delete list", vec2(440.0, 212.0), title, actions, |ui, body, actions| {
        let text = format!("“{}” hesabından tamamen silinir. Bu işlem geri alınamaz.", list.title);
        let text = wrapped(ui, &text, fonts::regular(14.5), c.muted, body.width() - 2.0 * EDGE);
        ui.painter().galley(body.min + vec2(EDGE, 0.0), text, c.muted);
        if footer(ui, body, "Sil", actions) {
            actions.push(Action::DeleteList);
        }
    });
}

fn clear_view(ui: &Ui, actions: &mut Vec<Action>) {
    let c = colors();
    let title = "İstatistikler silinsin mi?";
    window(ui, "clear stats", vec2(440.0, 212.0), title, actions, |ui, body, actions| {
        let text = "Bu bilgisayarda tutulan bütün dinleme sayıları silinir. Bu işlem geri alınamaz. \
                    YouTube geçmişine dokunulmaz.";
        let text = wrapped(ui, text, fonts::regular(14.5), c.muted, body.width() - 2.0 * EDGE);
        ui.painter().galley(body.min + vec2(EDGE, 0.0), text, c.muted);
        if footer(ui, body, "Sil", actions) {
            actions.push(Action::ClearStats);
        }
    });
}

fn text_view(
    ui: &Ui,
    title: &str,
    parts: &Lazy<Vec<(String, String)>>,
    actions: &mut Vec<Action>,
) {
    let c = colors();
    window(ui, "text", vec2(520.0, 480.0), title, actions, |ui, body, _| {
        let body = Rect::from_min_max(body.min + vec2(EDGE, 0.0), body.max - vec2(8.0, 12.0));
        region(ui, "parts", body, |ui| {
            lazy(ui, parts, |ui, parts| {
                ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    ui.set_max_width(ui.available_width() - GUTTER);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for (name, text) in parts {
                        if !name.is_empty() {
                            ui.label(RichText::new(name).font(fonts::bold(13.0)).color(c.muted));
                        }
                        let text = RichText::new(text).font(fonts::regular(15.0)).color(c.text);
                        ui.label(text.line_height(Some(23.0)));
                        ui.add_space(12.0);
                    }
                });
            });
        });
    });
}

/// Ortada açılan pencere; dışına tıklanınca ya da Esc ile kapanır. `add` başlığın altındaki
/// alanı alır.
pub(super) fn window(
    ui: &Ui,
    name: &str,
    size: Vec2,
    title: &str,
    actions: &mut Vec<Action>,
    add: impl FnOnce(&mut Ui, Rect, &mut Vec<Action>),
) {
    let c = colors();
    let size = vec2(size.x, size.y.min(ui.max_rect().height() - 80.0));
    let frame = Frame::new()
        .fill(c.raised)
        .stroke(Stroke::new(1.0, c.over(30)))
        .corner_radius(12)
        .inner_margin(Margin::ZERO);
    let modal = Modal::new(Id::unique(name))
        .frame(frame)
        .backdrop_color(Color32::from_black_alpha(150))
        .show(ui.ctx(), |ui| {
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let title = line(ui, title, fonts::bold(21.0), c.text, size.x - 100.0);
            let at = rect.min + vec2(EDGE, 36.0 - title.size().y / 2.0);
            ui.painter().galley(at, title, c.text);
            let close = rect.right_top() + vec2(-34.0, 36.0);
            let close = Rect::from_center_size(close, vec2(36.0, 36.0));
            if small_icon(ui, "close", icons::CLOSE, close, "Kapat", c.text) {
                actions.push(Action::Dialog(None));
            }
            add(ui, Rect::from_min_max(rect.min + vec2(0.0, HEADER), rect.max), actions);
        });
    if modal.should_close() {
        actions.push(Action::Dialog(None));
    }
}

/// Alttaki "Vazgeç" ve asıl düğme; asıl düğmeye basıldıysa `true`.
fn footer(ui: &mut Ui, body: Rect, ok: &str, actions: &mut Vec<Action>) -> bool {
    let min = pos2(body.left() + EDGE, body.bottom() - 58.0);
    let area = Rect::from_min_max(min, body.max - vec2(EDGE, 22.0));
    region(ui, "footer", area, |ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let clicked = primary_button(ui, ok);
            let at = pos2(ui.cursor().right() - 6.0, area.center().y);
            if outlined(ui, at, Align2::RIGHT_CENTER, "Vazgeç").0 {
                actions.push(Action::Dialog(None));
            }
            clicked
        })
        .inner
    })
}

/// Adı üstünde yazı alanı; tek satırlıkta Enter'a basıldıysa `true`.
pub(super) fn text_field(ui: &mut Ui, name: &str, text: &mut String, rows: usize, focus: bool) -> bool {
    let c = colors();
    ui.label(RichText::new(name).font(fonts::bold(13.0)).color(c.muted));
    ui.add_space(6.0);
    let size = vec2(ui.available_width(), 18.0 + rows as f32 * 21.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let id = ui.scope_id().with(name);
    let focused = ui.memory(|m| m.has_focus(id));
    let round = CornerRadius::same(6);
    ui.painter().rect_filled(rect, round, c.over(18));
    let border = Stroke::new(1.0, if focused { c.accent } else { c.over(40) });
    ui.painter().rect_stroke(rect, round, border, StrokeKind::Inside);
    let edit = if rows == 1 { TextEdit::singleline(text) } else { TextEdit::multiline(text) };
    let inner = rect.shrink2(vec2(12.0, 9.0));
    let edit = edit
        .id(id)
        .font(fonts::regular(15.0))
        .text_color(c.text)
        .frame(Frame::NONE)
        .desired_rows(rows)
        .desired_width(inner.width());
    let field = region(ui, name, inner, |ui| ui.add(edit));
    if focus {
        field.request_focus();
    }
    rows == 1 && field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}
