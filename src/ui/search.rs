//! Üstteki arama kutusu ve yazarken altında açılan öneriler.

use egui::{
    Align2, Area, CornerRadius, CursorIcon, Frame, Id, Key, Modifiers, Order, Rect, RichText, Sense,
    Stroke, StrokeKind, TextEdit, Ui, pos2, vec2,
};

use super::widgets::*;
use crate::api::Suggestion;
use crate::app::{Action, App, Body};
use crate::fonts;
use crate::icons;
use crate::theme::colors;

/// Öneri listesinin durumu.
#[derive(Default)]
pub struct Dropdown {
    pub(super) open: bool,
    /// Öneri listesinin bu karede ekranda kapladığı alan (video maskesi için).
    pub(super) rect: Option<Rect>,
    /// Ok tuşlarıyla gelinen satır.
    picked: Option<usize>,
}

impl App {
    pub(super) fn search_box(&mut self, ui: &mut Ui, rect: Rect, actions: &mut Vec<Action>) {
        let c = colors();
        let id = ui.scope_id().with("search");
        let focused = ui.memory(|m| m.has_focus(id));
        let round = CornerRadius::same(8);
        ui.painter().rect_filled(rect, round, c.over(if focused { 12 } else { 24 }));
        let border = Stroke::new(1.0, c.over(if focused { 70 } else { 30 }));
        ui.painter().rect_stroke(rect, round, border, StrokeKind::Inside);
        let icon = pos2(rect.left() + 24.0, rect.center().y);
        icons::paint(ui, icons::SEARCH, icon, 18.0, c.muted);

        let count = self.suggestions.list.len();
        self.look.dropdown.picked = self.look.dropdown.picked.filter(|i| *i < count);
        if focused && self.look.dropdown.open && count > 0 {
            // Yazı kutusundan önce alıyoruz; yoksa imleci başa sona götürürlerdi.
            let picked = &mut self.look.dropdown.picked;
            ui.input_mut(|input| {
                if input.consume_key(Modifiers::NONE, Key::ArrowDown) {
                    *picked = picked.map_or(Some(0), |i| Some(i + 1)).filter(|i| *i < count);
                }
                if input.consume_key(Modifiers::NONE, Key::ArrowUp) {
                    *picked = picked.map_or(Some(count - 1), |i| i.checked_sub(1));
                }
            });
        }

        let inner = Rect::from_min_max(
            pos2(rect.left() + 48.0, rect.top()),
            pos2(rect.right() - 40.0, rect.bottom()),
        );
        let edit = TextEdit::singleline(&mut self.query)
            .id(id)
            .hint_text(RichText::new("Şarkı, albüm, sanatçı arayın ya da bağlantı yapıştırın").color(c.muted))
            .font(fonts::regular(15.0))
            .frame(Frame::NONE)
            .align(Align2::LEFT_CENTER)
            .desired_width(inner.width());
        let field = ui.put(inner, edit);
        if std::mem::take(&mut self.focus_search) {
            field.request_focus();
        }
        if field.changed() || field.gained_focus() {
            self.look.dropdown = Dropdown { open: true, rect: None, picked: None };
            actions.push(Action::Suggest(self.query.clone()));
        }
        if field.lost_focus() {
            let (enter, leave) = ui.input(|i| {
                (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape) || i.key_pressed(Key::Tab))
            });
            if enter {
                let picked = self.look.dropdown.picked.and_then(|i| self.suggestions.list.get(i));
                actions.push(picked.map_or(Action::Search, Action::from));
            }
            if enter || leave {
                self.look.dropdown.open = false;
            }
        }

        let page = self.page();
        let searching = page.loading && matches!(page.body, Body::Search { .. })
            || self.suggestions.is_reading_link();
        let end = Rect::from_center_size(pos2(rect.right() - 22.0, rect.center().y), vec2(28.0, 28.0));
        if searching {
            spinner(ui, end.center(), 16.0, c.muted);
        } else if !self.query.is_empty()
            && small_icon(ui, "clear", icons::CLOSE, end, "Temizle", c.muted)
        {
            self.focus_search = true;
            self.query.clear();
            actions.push(Action::Suggest(String::new()));
        }
        if self.look.dropdown.open && count > 0 {
            self.suggestion_list(ui, id, rect, actions);
        }
    }

    fn suggestion_list(&mut self, ui: &Ui, id: Id, below: Rect, actions: &mut Vec<Action>) {
        let c = colors();
        let height = |suggestion: &Suggestion| match suggestion {
            Suggestion::Query { .. } => 40.0,
            Suggestion::Card(_) => ROW,
        };
        let room = ui.ctx().content_rect().bottom() - below.bottom() - 40.0;
        let mut total = 16.0;
        let fits = |suggestion: &&Suggestion| {
            total += height(suggestion);
            total <= room
        };
        let list = self.suggestions.list.iter().take_while(fits).collect::<Vec<_>>();
        let size = vec2(below.width(), 16.0 + list.iter().map(|s| height(s)).sum::<f32>());
        let picked = self.look.dropdown.picked;
        let mut kit = kit!(self, actions);
        let mut chosen = None;
        let area = Area::new(id.with("suggestions"))
            .order(Order::Foreground)
            .fixed_pos(below.left_bottom() + vec2(0.0, 6.0));
        let shown = area.show(ui.ctx(), |ui| {
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            let round = CornerRadius::same(10);
            ui.painter().rect_filled(rect, round, c.raised);
            let border = Stroke::new(1.0, c.over(36));
            ui.painter().rect_stroke(rect, round, border, StrokeKind::Inside);
            let mut top = rect.top() + 8.0;
            for (i, suggestion) in list.iter().enumerate() {
                let min = pos2(rect.left() + 8.0, top);
                let row = Rect::from_min_size(min, vec2(rect.width() - 16.0, height(suggestion)));
                top = row.bottom();
                let item = ui.interact(row, ui.scope_id().with(i), Sense::click());
                hover_ground(ui, row, &item, picked == Some(i), 6);
                suggestion_row(ui, &mut kit, row, suggestion);
                if item.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    chosen = Some(Action::from(*suggestion));
                }
            }
        });
        self.look.dropdown.rect = Some(shown.response.rect);
        if let Some(action) = chosen {
            actions.push(action);
            self.look.dropdown.open = false;
            self.look.dropdown.rect = None;
            ui.memory_mut(|m| m.surrender_focus(id));
        }
        let outside = ui.input(|i| {
            let at = i.pointer.interact_pos().filter(|_| i.pointer.any_pressed());
            at.is_some_and(|at| !below.contains(at) && !shown.response.rect.contains(at))
        });
        if outside {
            self.look.dropdown.open = false;
            self.look.dropdown.rect = None;
        }
    }
}

fn suggestion_row(ui: &Ui, kit: &mut Kit<'_>, row: Rect, suggestion: &Suggestion) {
    let c = colors();
    match suggestion {
        Suggestion::Query { text, searched_before } => {
            let icon = if *searched_before { icons::HISTORY } else { icons::SEARCH };
            let at = row.left_center() + vec2(20.0, 0.0);
            icons::paint(ui, icon, at, 18.0, c.muted);
            let text = line(ui, text, fonts::regular(15.0), c.text, row.width() - 56.0);
            let at = pos2(row.left() + 44.0, row.center().y - text.size().y / 2.0);
            ui.painter().galley(at, text, c.text);
        }
        Suggestion::Card(card) => {
            let cover = Rect::from_min_size(row.min + vec2(4.0, 8.0), vec2(40.0, 40.0));
            kit.picture(ui, card.thumb.as_deref(), cover, card.is_artist());
            let left = cover.right() + 14.0;
            let width = row.right() - left - 12.0;
            let title = line(ui, &card.title, fonts::bold(14.5), c.text, width);
            ui.painter().galley(pos2(left, row.top() + 9.0), title, c.text);
            let about = line(ui, &card.subtitle, fonts::regular(13.0), c.muted, width);
            ui.painter().galley(pos2(left, row.top() + 29.0), about, c.muted);
        }
    }
}
