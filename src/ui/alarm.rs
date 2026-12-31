//! Müzikle uyanma: ayar bölümü ve alarm çalınca açılan pencere.

use egui::{Align2, CornerRadius, CursorIcon, Rect, Sense, Ui, pos2, vec2};

use super::dialogs::{EDGE, window};
use super::settings::{long_slider, named_value, option};
use super::widgets::*;
use crate::alarm::{Alarm, Wake};
use crate::app::{Action, App};
use crate::fonts;
use crate::icons;
use crate::settings::Settings;
use crate::stats::WEEKDAYS;
use crate::theme::colors;

const DAY: u32 = 24 * 60;
/// Dakika bu adımlarla değişir.
const STEP: u32 = 5;

impl App {
    pub(super) fn alarm_panel(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let c = colors();
        let now = self.settings.clone();
        let alarm = &now.alarm;
        let change = |actions: &mut Vec<Action>, alarm: Alarm| {
            actions.push(Action::Change(Settings { alarm, ..now.clone() }));
        };
        let about = match self.alarm_text() {
            Some(text) => format!("{text} çalacak. Müzik kısık başlar, bir dakikada açılır."),
            None => "Seçtiğin saatte müzik kısık başlar, bir dakikada açılır.".into(),
        };
        if option(ui, "Müzikle uyan", &about, alarm.on) {
            change(actions, Alarm { on: !alarm.on, ..alarm.clone() });
        }

        // Saati değiştirmek alarmı da açar; kurup açmayı unutmak kolay.
        let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 124.0), Sense::hover());
        let center = area.center();
        let (hour, minute) = (alarm.minute / 60, alarm.minute % 60);
        let ink = if alarm.on { c.text } else { c.muted };
        ui.painter().text(center - vec2(0.0, 4.0), Align2::CENTER_CENTER, ":", fonts::bold(44.0), ink);
        for (name, x, text, step) in [("hour", -52.0, hour, 60), ("minute", 52.0, minute, STEP)] {
            let up = if step == 60 { alarm.minute + 60 } else { hour * 60 + (minute / STEP + 1) * STEP % 60 };
            let down = if step == 60 {
                alarm.minute + DAY - 60
            } else {
                hour * 60 + (minute.div_ceil(STEP) + 60 / STEP - 1) * STEP % 60
            };
            let center = center + vec2(x, 0.0);
            let number = format!("{text:02}");
            ui.painter().text(center, Align2::CENTER_CENTER, number, fonts::bold(44.0), ink);
            for (icon, y, minute) in [(icons::UP, -46.0, up), (icons::DOWN, 46.0, down)] {
                let rect = Rect::from_center_size(center + vec2(0.0, y), vec2(64.0, 30.0));
                let button = ui.interact(rect, ui.scope_id().with((name, icon.name)), Sense::click());
                if button.hovered() {
                    ui.painter().rect_filled(rect, CornerRadius::same(8), c.over(26));
                }
                icons::paint(ui, icon, rect.center(), 20.0, c.muted);
                if button.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    change(actions, Alarm { on: true, minute: minute % DAY, ..alarm.clone() });
                }
            }
        }

        ui.add_space(12.0);
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
        let step = (row.width() + 8.0) / 7.0;
        for (i, name) in WEEKDAYS.into_iter().enumerate() {
            let min = row.min + vec2(i as f32 * step, 0.0);
            let rect = Rect::from_min_size(min, vec2(step - 8.0, row.height()));
            if chip(ui, rect, name, alarm.days[i]) {
                let mut days = alarm.days;
                days[i] = !days[i];
                change(actions, Alarm { days, ..alarm.clone() });
            }
        }
        ui.add_space(8.0);
        small_text(ui, match alarm.repeats() {
            true => "Her hafta bu günlerde çalar.",
            false => "Gün seçmezsen yalnızca bir kez çalar.",
        });

        ui.add_space(14.0);
        let playing = self.current_track().cloned();
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::hover());
        ui.painter().rect_filled(row, CornerRadius::same(8), c.over(16));
        let cover = Rect::from_center_size(row.left_center() + vec2(34.0, 0.0), vec2(44.0, 44.0));
        let (thumb, title, about) = match &alarm.wake {
            Wake::Queue => (None, "Kaldığın yerden", "Sıradaki müzik sürer".to_owned()),
            Wake::Song(track) => {
                (track.thumb.as_deref(), track.title.as_str(), format!("{}, ardından benzerleri", track.artist))
            }
            Wake::List(list) => (list.thumb.as_deref(), list.title.as_str(), "Karışık çalar".to_owned()),
        };
        if alarm.wake == Wake::Queue {
            icons::paint(ui, icons::ALARM, cover.center(), 24.0, c.text);
        } else {
            kit!(self, actions).cover(ui, thumb, cover);
        }
        let other = match (&alarm.wake, playing) {
            (Wake::Queue, Some(track)) => Some(("Çalan şarkıyı seç", Wake::Song(track))),
            (Wake::Queue, None) => None,
            _ => Some(("Kaldığım yerden", Wake::Queue)),
        };
        let mut right = row.right() - 14.0;
        if let Some((name, wake)) = other {
            let at = pos2(right, row.center().y);
            let (clicked, width) = outlined(ui, at, Align2::RIGHT_CENTER, name);
            right -= width + 12.0;
            if clicked {
                change(actions, Alarm { wake, ..alarm.clone() });
            }
        }
        let left = cover.right() + 14.0;
        let title = line(ui, title, fonts::bold(14.5), c.text, right - left);
        ui.painter().galley(pos2(left, row.center().y - 19.0), title, c.text);
        let about = line(ui, &about, fonts::regular(13.0), c.muted, right - left);
        ui.painter().galley(pos2(left, row.center().y + 1.0), about, c.muted);
        ui.add_space(8.0);
        small_text(ui, "Başka bir şeyle uyanmak için şarkının ya da listenin menüsünden “Bununla uyan” de.");

        ui.add_space(14.0);
        named_value(ui, "Ses düzeyi", &format!("%{:.0}", alarm.volume * 100.0));
        if let Some(at) = long_slider(ui, "alarm volume", alarm.volume) {
            let volume = ((at * 20.0).round() / 20.0).max(0.05);
            if volume != alarm.volume {
                change(actions, Alarm { volume, ..alarm.clone() });
            }
        }
        ui.add_space(10.0);
        small_text(
            ui,
            "Bilgisayar ve Tını açık kalmalı; ekran kapanabilir. Son 12 saatte Tını, bilgisayarın \
             kendiliğinden uyumasını engeller. Pencereyi kapatırsan saatin yanında bekler. Müzik \
             başlamazsa Windows'un alarm sesi çalar.",
        );
    }
}

fn small_text(ui: &mut Ui, text: &str) {
    let c = colors();
    let text = wrapped(ui, text, fonts::regular(13.0), c.muted, ui.available_width() - 8.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), text.size().y), Sense::hover());
    ui.painter().galley(rect.min, text, c.muted);
}

/// Alarm çalınca açılan pencere. Kapatılırsa müzik sürer.
pub(super) fn wake_view(ui: &Ui, clock: &str, song: &str, actions: &mut Vec<Action>) {
    let c = colors();
    let title = format!("Günaydın! Saat {clock}");
    window(ui, "wake", vec2(460.0, 212.0), &title, actions, |ui, body, actions| {
        let width = body.width() - 2.0 * EDGE;
        let song = line(ui, song, fonts::regular(15.0), c.muted, width);
        ui.painter().galley(body.min + vec2(EDGE, 4.0), song, c.muted);
        let y = body.bottom() - 42.0;
        let stop = Rect::from_center_size(pos2(body.right() - EDGE - 80.0, y), vec2(160.0, 36.0));
        if chip(ui, stop, "Müziği durdur", true) {
            actions.push(Action::AnswerAlarm { snooze: false });
        }
        if outlined(ui, pos2(stop.left() - 10.0, y), Align2::RIGHT_CENTER, "10 dk ertele").0 {
            actions.push(Action::AnswerAlarm { snooze: true });
        }
    });
}
