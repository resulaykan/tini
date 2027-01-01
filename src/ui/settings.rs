//! Ayar penceresi: solda bölümler, sağda seçili bölümün ayarları.

use egui::{
    Align2, Color32, CornerRadius, CursorIcon, Popup, Rect, Response, ScrollArea, Sense, Shape,
    Stroke, StrokeKind, Ui, pos2, vec2,
};

use super::dialogs::{text_field, window};
use super::player::nominal;
use super::widgets::*;
use super::{avatar, logo, premium_badge};
use crate::app::{Account, Action, App, Panel};
use crate::equalizer::{BANDS, LIMIT, PRESETS, response};
use crate::player::Speaker;
use crate::icons::{self, Icon};
use crate::settings::{LONGEST_FADE, Settings, Theme};
use crate::shell::Graphics;
use crate::tempo::{PITCH, SPEEDS};
use crate::theme::{ACCENTS, colors};
use crate::{discord, fonts, translate, update};

/// "Her şey yolunda" ışığı.
const GOOD: Color32 = Color32::from_rgb(0x2E, 0xC4, 0x71);

/// Hazır hızlar: adı, hızı ve tonun onu izleyip izlemediği.
const TEMPOS: [(&str, f32, bool); 3] =
    [("Slowed", 0.85, true), ("Normal", 1.0, false), ("Nightcore", 1.25, true)];

const PANELS: [(Panel, &str, Icon); 9] = [
    (Panel::Look, "Görünüm", icons::PALETTE),
    (Panel::Playback, "Oynatma", icons::MUSIC),
    (Panel::Sound, "Ses", icons::EQUALIZER),
    (Panel::Tempo, "Hız ve ton", icons::TEMPO),
    (Panel::Alarm, "Uyanma", icons::ALARM),
    (Panel::Program, "Uygulama", icons::PROGRAM),
    (Panel::Performance, "Performans", icons::SPEED),
    (Panel::Account, "Hesap", icons::PERSON),
    (Panel::About, "Hakkında", icons::INFO),
];

impl App {
    pub(super) fn settings_view(&mut self, ui: &Ui, panel: Panel, actions: &mut Vec<Action>) {
        let c = colors();
        window(ui, "settings", vec2(760.0, 580.0), "Ayarlar", actions, |ui, body, actions| {
            let (left, right) = body.split_left_right_at_x(body.left() + 212.0);
            ui.painter().hline(body.x_range(), body.top(), Stroke::new(1.0, c.over(24)));
            ui.painter().vline(right.left(), right.y_range(), Stroke::new(1.0, c.over(24)));
            if let Some(panel) = panel_list(ui, left, panel) {
                actions.push(Action::Dialog(Some(panel)));
            }
            // Seçili kutuların çerçevesi taşıyor; soldan biraz pay bırak.
            let right = right.shrink2(vec2(24.0, 0.0));
            // Kaydırma alanı kenarlarını soldurarak boyuyor; pencerenin yuvarlak köşesine değmesin.
            let area = right.with_max_x(body.right() - 12.0);
            region(ui, ("panel", panel as u8), area, |ui| {
                ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.add_space(18.0);
                    ui.horizontal_top(|ui| {
                        ui.add_space(4.0);
                        ui.vertical(|ui| {
                            ui.set_width(right.width() - 8.0);
                            ui.spacing_mut().item_spacing.y = 0.0;
                            match panel {
                                Panel::Look => self.look_panel(ui, actions),
                                Panel::Playback => self.playback_panel(ui, actions),
                                Panel::Sound => self.sound_panel(ui, actions),
                                Panel::Tempo => self.tempo_panel(ui, actions),
                                Panel::Alarm => self.alarm_panel(ui, actions),
                                Panel::Program => self.program_panel(ui, actions),
                                Panel::Performance => self.performance_panel(ui, actions),
                                Panel::Account => self.account_panel(ui, actions),
                                Panel::About => self.about_panel(ui, actions),
                            }
                            ui.add_space(18.0);
                        });
                    });
                });
            });
        });
    }

    fn look_panel(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let c = colors();
        let now = &self.settings;
        #[cfg(target_os = "macos")]
        label(ui, "Tema", "Otomatik, macOS'un açık/koyu seçimini izler.");
        #[cfg(not(target_os = "macos"))]
        label(ui, "Tema", "Otomatik, Windows'un açık/koyu seçimini izler.");
        let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 128.0), Sense::hover());
        let themes = [(Theme::Auto, "Otomatik"), (Theme::Dark, "Koyu"), (Theme::Light, "Açık")];
        for (i, (theme, name)) in themes.into_iter().enumerate() {
            let min = area.min + vec2(i as f32 * 164.0, 8.0);
            let rect = Rect::from_min_size(min, vec2(150.0, 86.0));
            let button = ui.interact(rect, ui.scope_id().with(name), Sense::click());
            preview(ui, rect, theme);
            let selected = now.theme == theme;
            let border = match (selected, button.hovered()) {
                (true, _) => Stroke::new(2.0, c.accent),
                (_, true) => Stroke::new(1.0, c.over(140)),
                _ => Stroke::new(1.0, c.over(50)),
            };
            ui.painter().rect_stroke(rect, CornerRadius::same(8), border, StrokeKind::Outside);
            let at = pos2(rect.center().x, rect.bottom() + 16.0);
            let (font, color) =
                if selected { (fonts::bold(13.5), c.text) } else { (fonts::regular(13.5), c.muted) };
            ui.painter().text(at, Align2::CENTER_CENTER, name, font, color);
            if button.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                actions.push(Action::Change(Settings { theme, ..now.clone() }));
            }
        }

        ui.add_space(18.0);
        label(ui, "Vurgu rengi", ACCENTS[now.accent.min(ACCENTS.len() - 1)].0);
        let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
        for (accent, (name, dark, light)) in ACCENTS.into_iter().enumerate() {
            let center = area.left_center() + vec2(18.0 + accent as f32 * 46.0, 0.0);
            let rect = Rect::from_center_size(center, vec2(38.0, 38.0));
            let button = ui.interact(rect, ui.scope_id().with(("accent", accent)), Sense::click());
            let color = if c.dark { dark } else { light };
            ui.painter().circle_filled(center, 14.0, color);
            if now.accent == accent {
                ui.painter().circle_stroke(center, 18.0, Stroke::new(2.0, color));
                icons::paint(ui, icons::CHECK, center, 18.0, Color32::WHITE);
            } else if button.hovered() {
                ui.painter().circle_stroke(center, 18.0, Stroke::new(1.0, c.over(110)));
            }
            if button.on_hover_text(name).clicked() {
                actions.push(Action::Change(Settings { accent, ..now.clone() }));
            }
        }

        ui.add_space(12.0);
        if option(ui, "Kapak ışığı", "Arka planın üstü kapağın rengini alır.", now.glow) {
            actions.push(Action::Change(Settings { glow: !now.glow, ..now.clone() }));
        }
        ui.add_space(4.0);
        let about = "Oynatıcı sayfasında, kapağın altında müzikle birlikte oynayan çubuklar.";
        if option(ui, "Ses görselleştirici", about, now.visualizer) {
            actions.push(Action::Change(Settings { visualizer: !now.visualizer, ..now.clone() }));
        }
    }

    fn playback_panel(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let now = &self.settings;
        let playing = match self.kbps {
            Some(kbps) => format!("Şu an çalan {} kbps. {}", nominal(kbps), self.quality_note()),
            None => "Sonraki şarkıdan başlayarak geçerli olur.".into(),
        };
        label(ui, "Ses kalitesi", &playing);
        ui.add_space(6.0);
        // Seçimin kendisi saklı duruyor; Premium olunca yeniden geçerli.
        let locked = self.premium() == Some(false);
        let high = if locked { "256 kbps, Premium hesapla açılır" } else { "256 kbps, varsa" };
        let choices = [
            (true, "Yüksek", high),
            (false, "Normal", "128 kbps, daha az internet harcar"),
        ];
        for (high_quality, name, about) in choices {
            let on = (now.high_quality && !locked) == high_quality;
            if radio(ui, name, about, on, locked && high_quality) {
                actions.push(Action::Change(Settings { high_quality, ..now.clone() }));
            }
        }
        ui.add_space(14.0);
        let about = "Sıra bitince benzer şarkılarla devam eder.";
        if option(ui, "Otomatik çalma", about, now.autoplay) {
            actions.push(Action::Change(Settings { autoplay: !now.autoplay, ..now.clone() }));
        }
        ui.add_space(8.0);
        let about = "Yabancı sözlerin altında Türkçesi çıkar. Bunun için sözler MyMemory adlı ücretsiz \
                     servise gönderilir; hesabın ve şarkının adı gitmez. Çevrilenler \
                     bilgisayarında saklanır.";
        if option(ui, "Söz çevirisi", about, now.translate) {
            actions.push(Action::Change(Settings { translate: !now.translate, ..now.clone() }));
        }
        if now.translate {
            self.translation_email(ui, actions);
        }
        ui.add_space(8.0);
        let about = match &self.history_error {
            Some(error) if now.history => format!("Son çalınan geçmişe işlenemedi: {error}"),
            _ => "Çaldıkların YouTube geçmişine işlenir, öneriler de buna göre gelir. \
                  Kapatırsan burada dinlediklerin hesabında görünmez."
                .into(),
        };
        if option(ui, "Dinleme geçmişi", &about, now.history) {
            actions.push(Action::Change(Settings { history: !now.history, ..now.clone() }));
        }
        ui.add_space(8.0);
        let about = "Ne dinlediğini sayar; soldaki İstatistik sayfasında görünür. Yalnızca bu \
                     bilgisayarda durur.";
        if option(ui, "Dinleme istatistikleri", about, now.stats) {
            actions.push(Action::Change(Settings { stats: !now.stats, ..now.clone() }));
        }
    }

    fn translation_email(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let c = colors();
        let now = &self.settings;
        ui.add_space(4.0);
        note(
            ui,
            "E-posta adresini yazarsan MyMemory günlük hakkını 10 katına çıkarır. Adres, çevrilecek \
             sözlerle birlikte MyMemory'ye gider; boş bırakırsan gitmez.",
        );
        ui.add_space(12.0);
        let mut email = now.translate_email.clone();
        text_field(ui, "E-posta (isteğe bağlı)", &mut email, 1, false);
        let email = email.chars().filter(|c| !c.is_whitespace()).take(120).collect::<String>();
        let (color, text) = match email.as_str() {
            "" => (c.over(110), "Günde 5.000 harf"),
            email if translate::is_email(email) => (GOOD, "Günde 50.000 harf"),
            _ => (c.error, "Adres tam değil, bu hâliyle kullanılmaz"),
        };
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
        status(ui, row, color, text);
        if email != now.translate_email {
            actions.push(Action::Change(Settings { translate_email: email, ..now.clone() }));
        }
    }

    fn tempo_panel(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let now = &self.settings;
        label(ui, "Hız ve ton", "Normal'e dönene kadar bütün şarkılar böyle çalar.");
        ui.add_space(12.0);
        tempo_controls(ui, now, actions);
        ui.add_space(12.0);
        let about = "Plaktaki gibi: hızlanınca ses incelir, yavaşlayınca kalınlaşır. Kapalıyken \
                     hız değişse de ton aynı kalır.";
        if option(ui, "Ton hızı izlesin", about, now.pitch_follows) {
            let pitch_follows = !now.pitch_follows;
            actions.push(Action::Change(Settings { pitch_follows, ..now.clone() }));
        }
    }

    fn sound_panel(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let c = colors();
        let now = &self.settings;
        label(ui, "Ses çıkışı", "Yalnızca Tını'yı etkiler; oyunlar ve diğer programlar aynı kalır.");
        let missing = self.player.astray();
        let name = match &now.speaker {
            #[cfg(target_os = "macos")]
            None => "macOS'ta ne seçiliyse".to_owned(),
            #[cfg(not(target_os = "macos"))]
            None => "Windows'ta ne seçiliyse".to_owned(),
            Some(speaker) if missing => format!("{} (bağlı değil)", speaker.name),
            Some(speaker) => speaker.name.clone(),
        };
        let button = dropdown(ui, "speaker", &name);
        Popup::menu(&button).width(button.rect.width()).show(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            // Seçili olan bağlı değilse de listede dursun.
            let gone = now.speaker.iter().filter(|s| !self.speakers.iter().any(|other| other.id == s.id));
            let named = self.speakers.iter().chain(gone).map(|s| (Some(s), s.name.as_str()));
            #[cfg(target_os = "macos")]
            let system_default = "macOS'ta ne seçiliyse";
            #[cfg(not(target_os = "macos"))]
            let system_default = "Windows'ta ne seçiliyse";
            for (speaker, name) in [(None, system_default)].into_iter().chain(named) {
                let id = |speaker: Option<&Speaker>| speaker.map(|speaker| speaker.id.clone());
                let on = id(speaker) == id(now.speaker.as_ref());
                if dropdown_item(ui, name, on, button.rect.width() - 14.0) && !on {
                    actions.push(Action::Change(Settings { speaker: speaker.cloned(), ..now.clone() }));
                }
            }
        });
        ui.add_space(16.0);
        let about = "Kısık şarkılar yükseltilir, fazla yüksek olanlar kısılır; hepsi aynı \
                     düzeyde çalar.";
        if option(ui, "Ses eşitleme", about, now.level) {
            actions.push(Action::Change(Settings { level: !now.level, ..now.clone() }));
        }
        ui.add_space(4.0);
        let about = "Bir bandı yukarı çekince o sesler yükselir. Çift tıklarsan sıfırlanır.";
        if option(ui, "Ekolayzır", about, now.equalizer) {
            actions.push(Action::Change(Settings { equalizer: !now.equalizer, ..now.clone() }));
        }
        ui.add_space(4.0);
        let preset = PRESETS.iter().position(|(_, gains)| now.equalizer && *gains == now.bands);
        if let Some(i) = chips(ui, PRESETS.iter().map(|(name, _)| *name), preset) {
            let bands = PRESETS[i].1;
            actions.push(Action::Change(Settings { equalizer: true, bands, ..now.clone() }));
        }
        ui.add_space(8.0);
        equalizer_bands(ui, now, actions);

        ui.add_space(10.0);
        let row = label(ui, "Yumuşak geçiş", "Şarkı biterken sıradaki usulca girer.");
        let (color, text) = match now.crossfade {
            0 => (c.muted, "Kapalı".to_owned()),
            seconds => (c.text, format!("{seconds} saniye")),
        };
        ui.painter().text(row.right_center(), Align2::RIGHT_CENTER, text, fonts::bold(14.0), color);
        let at = now.crossfade as f32 / LONGEST_FADE as f32;
        let crossfade = long_slider(ui, "crossfade", at).map(|at| (at * LONGEST_FADE as f32).round() as u32);
        if let Some(crossfade) = crossfade.filter(|seconds| *seconds != now.crossfade) {
            actions.push(Action::Change(Settings { crossfade, ..now.clone() }));
        }
    }

    fn program_panel(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let now = &self.settings;
        let about = "Pencereyi kapatınca müzik sürer, Tını saatin yanındaki simgede bekler. Tamamen \
                     kapatmak için simgeye sağ tıklayıp “Çık” de.";
        if option(ui, "Kapatınca arka planda çalış", about, now.tray) {
            actions.push(Action::Change(Settings { tray: !now.tray, ..now.clone() }));
        }
        ui.add_space(8.0);
        let about = if now.tray {
            "Bilgisayar açılınca Tını saatin yanında sessizce hazır bekler; pencere ve müzik açılmaz."
        } else {
            "Bilgisayar açılınca Tını'nın penceresi de açılır. Arka planda çalışma açık olsaydı \
             yalnızca saatin yanında beklerdi."
        };
        #[cfg(target_os = "macos")]
        let autostart_label = "macOS açılınca başla";
        #[cfg(not(target_os = "macos"))]
        let autostart_label = "Windows açılınca başla";
        if option(ui, autostart_label, about, self.autostart) {
            actions.push(Action::Autostart(!self.autostart));
        }
        let about = match &self.discord_status {
            discord::Status::Closed if now.discord => "Discord şu an kapalı; açılınca çalan şarkı profilinde görünür.".into(),
            discord::Status::Refused(why) if now.discord => format!("Discord kabul etmedi: {why}"),
            _ => "Çalan şarkı, profilinde “Dinliyor” olarak görünür. Kimlerin göreceğini \
                  Discord'daki etkinlik ayarın belirler."
                .to_owned(),
        };
        if option(ui, "Discord'da göster", &about, now.discord) {
            actions.push(Action::Change(Settings { discord: !now.discord, ..now.clone() }));
        }
        ui.add_space(8.0);
        self.repair_row(ui, actions);
    }

    fn performance_panel(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let c = colors();
        let now = &self.settings;
        let about = "Arayüzü işlemci yerine ekran kartı çizer. Kaydırma ve geçişler daha akıcı \
                     olur, karşılığında bellek kullanımı artar.";
        if option(ui, "Donanım hızlandırma", about, now.gpu) {
            actions.push(Action::Change(Settings { gpu: !now.gpu, ..now.clone() }));
        }
        ui.add_space(6.0);
        let (color, title, details) = match &self.graphics {
            Graphics::Cpu => (c.over(110), "Şu an işlemci çiziyor".to_owned(), "En az bellek kullanan yol."),
            Graphics::Gpu(name) => (
                GOOD,
                format!("Çizen: {name}"),
                #[cfg(target_os = "macos")]
                "Apple Metal. Ekranın kendi yenileme hızında (60–165 Hz) donanım hızlandırmalı çizer.",
                #[cfg(not(target_os = "macos"))]
                "Direct3D 11. Kapatırsan belleğin tamamı uygulama yeniden açılınca boşalır.",
            ),
            Graphics::Failed(why) => {
                (c.error, "Ekran kartı kullanılamadı, işlemci çiziyor".to_owned(), why.as_str())
            }
        };
        let width = ui.available_width();
        let details = wrapped(ui, details, fonts::regular(13.0), c.muted, width - 52.0);
        let size = vec2(width, details.size().y + 46.0);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        ui.painter().rect_filled(rect, CornerRadius::same(8), c.over(16));
        ui.painter().circle_filled(rect.min + vec2(20.0, 23.0), 4.5, color);
        let title = line(ui, &title, fonts::bold(14.0), c.text, width - 52.0);
        ui.painter().galley(rect.min + vec2(36.0, 13.0), title, c.text);
        ui.painter().galley(rect.min + vec2(36.0, 34.0), details, c.muted);
    }

    fn account_panel(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let c = colors();
        if self.account != Account::SignedIn {
            label(ui, "Oturum açılmadı", "Listelerin, önerilerin ve 256 kbps ses için Google ile oturum aç.");
            ui.add_space(12.0);
            if self.account == Account::SignedOut && primary_button(ui, "Oturum aç") {
                actions.push(Action::SignIn);
            }
            #[cfg(target_os = "macos")]
            if self.account == Account::SignedOut && crate::brave::is_installed() {
                ui.add_space(12.0);
                let about = "Google bu pencereyi reddederse: Brave'de açık olan YouTube Music oturumunu kullanır.";
                let row = label(ui, "Brave ile giriş", about);
                if outlined(ui, row.right_center(), Align2::RIGHT_CENTER, "Brave ile giriş").0 {
                    actions.push(Action::SignInWithBrave);
                }
            }
            return;
        }
        let profile = self.profile.clone().unwrap_or_default();
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 96.0), Sense::hover());
        let photo = Rect::from_min_size(rect.min + vec2(0.0, 8.0), vec2(72.0, 72.0));
        avatar(ui, &mut kit!(self, actions), &profile.name, profile.photo.as_deref(), photo);
        let left = photo.right() + 18.0;
        let name = if profile.name.is_empty() { "Yükleniyor…" } else { &profile.name };
        let name = line(ui, name, fonts::bold(20.0), c.text, rect.right() - left);
        ui.painter().galley(pos2(left, photo.top() + 10.0), name, c.text);
        let handle = line(ui, &profile.handle, fonts::regular(14.0), c.muted, rect.right() - left);
        ui.painter().galley(pos2(left, photo.top() + 40.0), handle, c.muted);

        ui.add_space(12.0);
        let about = match self.premium() {
            Some(true) => "256 kbps ses açık.",
            Some(false) => "Bu hesap Premium değil; 256 kbps kilitli, ses 128 kbps çalar.",
            None => "Premium olup olmadığına bakılıyor…",
        };
        let row = label(ui, "Üyelik", about);
        if self.premium() == Some(true) {
            premium_badge(ui, row.right_center(), Align2::RIGHT_CENTER);
        }
        ui.add_space(10.0);
        #[cfg(target_os = "macos")]
        let about = "Oturumun yalnızca bu bilgisayarda, kullanıcı hesabına özel şifrelenmiş durur.";
        #[cfg(not(target_os = "macos"))]
        let about = "Oturumun yalnızca bu bilgisayarda, Windows hesabınla şifrelenmiş durur.";
        let row = label(ui, "Oturum", about);
        if outlined(ui, row.right_center(), Align2::RIGHT_CENTER, "Çıkış yap").0 {
            actions.push(Action::SignOut);
        }
    }

    fn about_panel(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let c = colors();
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 88.0), Sense::hover());
        let mark = Rect::from_min_size(rect.min + vec2(0.0, 8.0), vec2(64.0, 64.0));
        logo(ui, mark.center(), 32.0);
        let left = mark.right() + 18.0;
        let name = line(ui, "Tını", fonts::bold(20.0), c.text, rect.right() - left);
        ui.painter().galley(pos2(left, mark.top() + 7.0), name, c.text);
        let version = format!("Sürüm {}", update::VERSION);
        let version = line(ui, &version, fonts::regular(14.0), c.muted, rect.right() - left);
        ui.painter().galley(pos2(left, mark.top() + 36.0), version, c.muted);

        ui.add_space(4.0);
        #[cfg(target_os = "macos")]
        let desc = "macOS için küçük bir YouTube Music istemcisi. Rust ile, tarayıcısız yazıldı. Kişisel \
             bir proje; YouTube ya da Google ile bağlantısı yok.";
        #[cfg(not(target_os = "macos"))]
        let desc = "Windows için küçük bir YouTube Music istemcisi. Rust ile, tarayıcısız yazıldı. Kişisel \
             bir proje; YouTube ya da Google ile bağlantısı yok.";
        note(ui, desc);
        ui.add_space(18.0);
        self.renewal_row(ui, actions);
        ui.add_space(8.0);
        let row = label(ui, "Yenilikler", "Hangi sürümde neyin değiştiği, tarayıcında açılır.");
        if outlined(ui, row.right_center(), Align2::RIGHT_CENTER, "Göster").0 {
            actions.push(Action::Browse(update::CHANGES));
        }
    }
}

/// Hazır hızlar ve iki kaydırıcı; hem ayarlarda hem oynatıcının menüsünde.
pub(super) fn tempo_controls(ui: &mut Ui, now: &Settings, actions: &mut Vec<Action>) {
    let chosen = TEMPOS.iter().position(|(_, speed, follows)| {
        (now.speed, now.pitch) == (*speed, 0.0) && (now.pitch_follows == *follows || *speed == 1.0)
    });
    if let Some(i) = chips(ui, TEMPOS.iter().map(|(name, ..)| *name), chosen) {
        let (_, speed, pitch_follows) = TEMPOS[i];
        actions.push(Action::Change(Settings { speed, pitch: 0.0, pitch_follows, ..now.clone() }));
    }
    ui.add_space(12.0);
    // Yarı hız ile iki kat, normale eşit uzaklıkta dursun diye katlarla ölçülüyor.
    let [slowest, fastest] = SPEEDS.map(f32::log2);
    let at = (now.speed.log2() - slowest) / (fastest - slowest);
    named_value(ui, "Hız", &speed_text(now.speed));
    if let Some(at) = long_slider(ui, "speed", at) {
        let speed = (egui::lerp(slowest..=fastest, at).exp2() * 20.0).round() / 20.0;
        if speed != now.speed {
            actions.push(Action::Change(Settings { speed, ..now.clone() }));
        }
    }
    let follows = now.pitch_follows && now.speed != 1.0;
    let text = match (now.pitch == 0.0, follows) {
        (true, true) => "Hızla birlikte".to_owned(),
        (true, false) => "Aynı".to_owned(),
        (false, true) => format!("Hızla birlikte, {:+} yarım ses", now.pitch),
        (false, false) => format!("{:+} yarım ses", now.pitch),
    };
    named_value(ui, "Ton", &text);
    if let Some(at) = long_slider(ui, "pitch", (now.pitch + PITCH) / (2.0 * PITCH)) {
        let pitch = (egui::lerp(-PITCH..=PITCH, at)).round() + 0.0; // -0 olmasın
        if pitch != now.pitch {
            actions.push(Action::Change(Settings { pitch, ..now.clone() }));
        }
    }
}

/// "0,85×" gibi.
pub(super) fn speed_text(speed: f32) -> String {
    format!("{:.2}", speed).trim_end_matches('0').trim_end_matches('.').replace('.', ",") + "×"
}

pub(super) fn named_value(ui: &mut Ui, name: &str, value: &str) {
    let c = colors();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, name, fonts::regular(13.5), c.muted);
    ui.painter().text(rect.right_center(), Align2::RIGHT_CENTER, value, fonts::bold(13.5), c.text);
}

/// Bütün satırı kaplayan kaydırıcı; tutuluyorsa getirildiği oran.
pub(super) fn long_slider(ui: &mut Ui, name: &str, at: f32) -> Option<f32> {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    let (bar, pointer) = slider(ui, name, rect.shrink2(vec2(8.0, 0.0)), at, 0.0, colors().accent);
    bar.on_hover_cursor(CursorIcon::PointingHand);
    pointer
}

/// On bant, üstlerinde sesin gerçekte nasıl değiştiğini gösteren eğriyle.
fn equalizer_bands(ui: &mut Ui, now: &Settings, actions: &mut Vec<Action>) {
    let c = colors();
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 150.0), Sense::hover());
    let rail = Rect::from_min_max(area.min + vec2(0.0, 12.0), area.max - vec2(0.0, 28.0));
    let column = area.width() / BANDS.len() as f32;
    let x = |octave: f32| area.left() + column * (octave + 0.5);
    let y = |gain: f32| rail.center().y - gain / LIMIT * rail.height() / 2.0;
    let color = if now.equalizer { c.accent } else { c.over(90) };

    ui.painter().hline(area.x_range(), rail.center().y, Stroke::new(1.0, c.over(30)));
    for (i, (hz, gain)) in BANDS.into_iter().zip(now.bands).enumerate() {
        let x = x(i as f32);
        let rect = Rect::from_center_size(pos2(x, rail.center().y), vec2(column, rail.height() + 20.0));
        let id = ui.scope_id().with(("band", i));
        let band = ui.interact(rect, id, Sense::click_and_drag());
        let active = band.hovered() || band.dragged();
        if band.double_clicked() {
            let mut bands = now.bands;
            bands[i] = 0.0;
            actions.push(Action::Equalizer(bands));
        } else if let Some(pointer) = band.interact_pointer_pos().filter(|_| band.dragged()) {
            let gain = (rail.center().y - pointer.y) / (rail.height() / 2.0) * LIMIT;
            let mut bands = now.bands;
            // Yarım desibellik adımlar; ortaya yaklaşınca sıfıra otursun.
            bands[i] = if gain.abs() < 0.8 { 0.0 } else { (gain * 2.0).round() / 2.0 };
            bands[i] = bands[i].clamp(-LIMIT, LIMIT);
            if bands != now.bands || !now.equalizer {
                actions.push(Action::Equalizer(bands));
            }
        }
        let line = Stroke::new(3.0, c.over(if active { 60 } else { 34 }));
        ui.painter().vline(x, rail.y_range(), line);
        let hz = if hz < 1000.0 { format!("{hz:.0}") } else { format!("{:.0}K", hz / 1000.0) };
        let (text, tone) = if active { (format!("{gain:+} dB"), c.text) } else { (hz, c.muted) };
        let at = pos2(x, area.bottom() - 9.0);
        ui.painter().text(at, Align2::CENTER_CENTER, text, fonts::regular(12.0), tone);
        band.on_hover_cursor(CursorIcon::ResizeVertical);
    }
    let curve = (0..=108).map(|i| {
        let octave = i as f32 / 12.0;
        let gain = response(&now.bands, BANDS[0] * octave.exp2());
        pos2(x(octave), y(gain.clamp(-LIMIT, LIMIT)))
    });
    ui.painter().add(Shape::line(curve.collect(), Stroke::new(2.0, color)));
    for (i, gain) in now.bands.into_iter().enumerate() {
        let center = pos2(x(i as f32), y(gain));
        ui.painter().circle_filled(center, 7.0, color);
        ui.painter().circle_filled(center, 3.0, c.raised);
    }
}

fn panel_list(ui: &Ui, area: Rect, now: Panel) -> Option<Panel> {
    let c = colors();
    let mut clicked = None;
    // Pencere kısaysa hepsi sığsın diye sıklaşıyorlar.
    let step = f32::min(46.0, (area.height() - 24.0) / PANELS.len() as f32).floor();
    for (i, (panel, name, icon)) in PANELS.into_iter().enumerate() {
        let min = area.min + vec2(12.0, 14.0 + i as f32 * step);
        let rect = Rect::from_min_size(min, vec2(area.width() - 24.0, step - 4.0));
        let item = ui.interact(rect, ui.scope_id().with(name), Sense::click());
        hover_ground(ui, rect, &item, panel == now, 8);
        let color = if panel == now { c.text } else { c.muted };
        icons::paint(ui, icon, rect.left_center() + vec2(24.0, BESIDE), 20.0, color);
        let at = rect.left_center() + vec2(48.0, 0.0);
        ui.painter().text(at, Align2::LEFT_CENTER, name, fonts::bold(14.0), color);
        if item.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            clicked = Some(panel);
        }
    }
    clicked
}

/// Ayarın adı ve altında açıklaması. Sağına düğme konabilsin diye yerini döner.
/// Bir ayarın altındaki uzunca açıklama.
fn note(ui: &mut Ui, text: &str) {
    let color = colors().muted;
    let text = wrapped(ui, text, fonts::regular(13.0), color, ui.available_width() - 24.0);
    let (rect, _) = ui.allocate_exact_size(text.size(), Sense::hover());
    ui.painter().galley(rect.min, text, color);
}

/// Renkli bir noktayla tek satırlık durum.
fn status(ui: &Ui, row: Rect, color: Color32, text: &str) {
    ui.painter().circle_filled(row.left_center() + vec2(6.0, 0.0), 4.5, color);
    let text = line(ui, text, fonts::regular(13.5), colors().text, row.width() - 20.0);
    ui.painter().galley(row.left_center() + vec2(20.0, -text.size().y / 2.0), text, colors().text);
}

fn label(ui: &mut Ui, title: &str, about: &str) -> Rect {
    let c = colors();
    let width = ui.available_width();
    let about = wrapped(ui, about, fonts::regular(13.0), c.muted, width - 110.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, about.size().y + 32.0), Sense::hover());
    let title = line(ui, title, fonts::bold(15.0), c.text, width - 110.0);
    ui.painter().galley(rect.min + vec2(0.0, 4.0), title, c.text);
    ui.painter().galley(rect.min + vec2(0.0, 26.0), about, c.muted);
    rect
}

/// Açılıp kapanan ayar; değiştirildiyse `true`.
pub(super) fn option(ui: &mut Ui, title: &str, about: &str, on: bool) -> bool {
    let rect = label(ui, title, about);
    ui.add_space(10.0);
    switch(ui, title, rect.right_center(), on)
}

/// Basınca altında seçenekleri açılan kutu.
fn dropdown(ui: &mut Ui, name: &str, text: &str) -> Response {
    let c = colors();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::hover());
    let button = ui.interact(rect, ui.scope_id().with(name), Sense::click());
    let ground = if button.hovered() || Popup::menu(&button).is_open() { 30 } else { 18 };
    ui.painter().rect_filled(rect, CornerRadius::same(8), c.over(ground));
    let text = line(ui, text, fonts::regular(14.0), c.text, rect.width() - 56.0);
    ui.painter().galley(rect.left_center() + vec2(14.0, -text.size().y / 2.0), text, c.text);
    let at = rect.right_center() - vec2(22.0, 0.0);
    icons::paint(ui, icons::DOWN, at, 16.0, c.muted);
    button.on_hover_cursor(CursorIcon::PointingHand)
}

fn dropdown_item(ui: &mut Ui, text: &str, on: bool, width: f32) -> bool {
    let c = colors();
    let (rect, item) = ui.allocate_exact_size(vec2(width, 38.0), Sense::click());
    hover_ground(ui, rect, &item, false, 6);
    if on {
        let at = rect.left_center() + vec2(18.0, 0.0);
        icons::paint(ui, icons::CHECK, at, 16.0, c.accent);
    }
    let font = if on { fonts::bold(14.0) } else { fonts::regular(14.0) };
    let text = line(ui, text, font, c.text, width - 46.0);
    ui.painter().galley(rect.left_center() + vec2(36.0, -text.size().y / 2.0), text, c.text);
    item.clicked()
}

fn radio(ui: &mut Ui, name: &str, about: &str, on: bool, locked: bool) -> bool {
    let c = colors();
    let sense = if locked { Sense::hover() } else { Sense::click() };
    let (rect, row) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), sense);
    if !locked {
        hover_ground(ui, rect, &row, false, 8);
    }
    let center = rect.left_center() + vec2(20.0, 0.0);
    let color = if on { c.accent } else { c.muted };
    ui.painter().circle_stroke(center, 8.0, Stroke::new(2.0, color));
    if on {
        ui.painter().circle_filled(center, 4.0, color);
    }
    let left = rect.left() + 44.0;
    let ink = if locked { c.muted } else { c.text };
    let title = line(ui, name, fonts::bold(14.0), ink, rect.width() - 60.0);
    ui.painter().galley(pos2(left, rect.top() + 8.0), title, ink);
    let about = line(ui, about, fonts::regular(13.0), c.muted, rect.width() - 90.0);
    ui.painter().galley(pos2(left, rect.top() + 28.0), about, c.muted);
    if locked {
        let at = rect.right_center() - vec2(22.0, 0.0);
        icons::paint(ui, icons::LOCK, at, 20.0, c.muted);
        return false;
    }
    row.on_hover_cursor(CursorIcon::PointingHand).clicked() && !on
}

/// Temanın küçük resmi: solda menü, sağda kutular. Otomatikte yarısı koyu, yarısı açık.
fn preview(ui: &Ui, rect: Rect, theme: Theme) {
    let round = CornerRadius::same(8);
    let (dark, light) = (Color32::from_gray(0x0E), Color32::from_gray(0xF4));
    let ground = if theme == Theme::Light { light } else { dark };
    ui.painter().rect_filled(rect, round, ground);
    if theme == Theme::Auto {
        let points = vec![
            rect.right_top() + vec2(-46.0, 0.0),
            rect.right_top() + vec2(-6.0, 0.0),
            rect.right_top() + vec2(0.0, 6.0),
            rect.right_bottom() + vec2(0.0, -6.0),
            rect.right_bottom() + vec2(-6.0, 0.0),
            rect.right_bottom() + vec2(-104.0, 0.0),
        ];
        ui.painter().add(Shape::convex_polygon(points, light, Stroke::NONE));
    }
    let gray = Color32::from_gray(0x80);
    let part = |x: f32, y: f32, width: f32, height: f32, color: Color32| {
        let part = Rect::from_min_size(rect.min + vec2(x, y), vec2(width, height));
        ui.painter().rect_filled(part, CornerRadius::same(2), color);
    };
    for i in 0..3 {
        part(12.0, 16.0 + i as f32 * 11.0, 22.0, 4.0, gray.gamma_multiply(0.7));
    }
    for i in 0..3 {
        part(46.0 + i as f32 * 32.0, 16.0, 26.0, 26.0, gray.gamma_multiply(0.55));
        part(46.0 + i as f32 * 32.0, 47.0, 18.0, 4.0, gray.gamma_multiply(0.7));
    }
    part(12.0, 68.0, 126.0, 3.0, gray.gamma_multiply(0.4));
    part(12.0, 68.0, 48.0, 3.0, colors().accent);
}
