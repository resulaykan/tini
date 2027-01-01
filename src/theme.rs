//! Renkler. Koyu ve açık için iki takım var; hangisinin geçerli olduğu her karenin
//! başında seçilir, çizim kodu yalnızca `colors()` diye sorar.

use std::cell::Cell;

use egui::{Color32, Context, ThemePreference};

use crate::settings::{Settings, Theme};

#[derive(Clone, Copy, PartialEq)]
pub struct Colors {
    pub dark: bool,
    pub background: Color32,
    /// Alttaki oynatıcı çubuğu.
    pub bar: Color32,
    /// Menüler ve ayar penceresi.
    pub raised: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub error: Color32,
    pub accent: Color32,
}

impl Colors {
    /// Zeminin üstüne binen yarı saydam ton: koyuda beyaz, açıkta siyah.
    pub fn over(&self, alpha: u8) -> Color32 {
        if self.dark { Color32::from_white_alpha(alpha) } else { Color32::from_black_alpha(alpha) }
    }

    /// Yazı renginin bir adım gerisi: sürekli duran ama öne çıkmaması gereken simgeler.
    pub fn quiet(&self) -> Color32 {
        self.over(190)
    }

    /// Oynatıcı çubuğunun zemini, sayfanın üstündeki ışıktan bir tutam alır.
    pub fn lit_bar(&self, glow: [f32; 3]) -> Color32 {
        self.lit(self.bar, glow, if self.dark { 0.35 } else { 0.3 })
    }

    /// Zemine ışıktan `share` kadarını katar.
    pub fn lit(&self, ground: Color32, glow: [f32; 3], share: f32) -> Color32 {
        let part = |i: usize| {
            let ground = f32::from(ground[i]);
            let far = glow[i] - ground;
            // Koyuda yalnızca açılır, açıkta yalnızca koyulur: ışık kapalıyken renk değişmez.
            (ground + share * if self.dark { far.max(0.0) } else { far.min(0.0) }).round() as u8
        };
        Color32::from_rgb(part(0), part(1), part(2))
    }

    /// Yazı rengindeki dolu düğmelerin üstüne yazılan renk.
    pub fn inverse(&self) -> Color32 {
        self.background
    }
}

const DARK: Colors = Colors {
    dark: true,
    background: Color32::from_rgb(0x03, 0x03, 0x03),
    bar: Color32::from_rgb(0x21, 0x21, 0x21),
    raised: Color32::from_rgb(0x28, 0x28, 0x28),
    text: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    muted: Color32::from_rgb(0xAA, 0xAA, 0xAA),
    error: Color32::from_rgb(0xF2, 0x8B, 0x82),
    accent: Color32::WHITE,
};

const LIGHT: Colors = Colors {
    dark: false,
    background: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    bar: Color32::from_rgb(0xF2, 0xF2, 0xF2),
    raised: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    text: Color32::from_rgb(0x0F, 0x0F, 0x0F),
    muted: Color32::from_rgb(0x60, 0x60, 0x60),
    error: Color32::from_rgb(0xB3, 0x1B, 0x12),
    accent: Color32::WHITE,
};

/// Vurgu renkleri: adı, koyu ve açık zemindeki hâli.
pub const ACCENTS: [(&str, Color32, Color32); 6] = [
    ("Kırmızı", Color32::from_rgb(0xFF, 0x00, 0x33), Color32::from_rgb(0xE6, 0x00, 0x2E)),
    ("Kehribar", Color32::from_rgb(0xF0, 0xB3, 0x5A), Color32::from_rgb(0xB8, 0x74, 0x10)),
    ("Yeşil", Color32::from_rgb(0x2E, 0xC4, 0x71), Color32::from_rgb(0x12, 0x8A, 0x49)),
    ("Mavi", Color32::from_rgb(0x4C, 0x9D, 0xFF), Color32::from_rgb(0x1A, 0x66, 0xD6)),
    ("Mor", Color32::from_rgb(0xA8, 0x7B, 0xFF), Color32::from_rgb(0x72, 0x45, 0xD8)),
    ("Pembe", Color32::from_rgb(0xFF, 0x6F, 0xB1), Color32::from_rgb(0xD0, 0x35, 0x7E)),
];

thread_local! {
    // Arayüzü tek thread çiziyor; renkleri her fonksiyona elden taşımaktan daha sade.
    static CURRENT: Cell<Colors> = const { Cell::new(DARK) };
}

pub fn colors() -> Colors {
    CURRENT.get()
}

/// Başka bir thread'de seçilmiş renkleri bu thread'de de geçerli kılar.
#[cfg(windows)]
pub fn adopt(colors: Colors) {
    CURRENT.set(colors);
}

/// Kapağın renginden çıkan ışık. Yazılar okunaklı kalsın diye parlak kapaklar kısılır,
/// karanlıklar biraz açılır.
pub fn glow(tint: Color32, dark: bool) -> [f32; 3] {
    let [r, g, b, _] = tint.to_array().map(f32::from);
    let brightest = r.max(g).max(b).max(40.0);
    [r, g, b].map(|part| if dark { part * 70.0 / brightest } else { 204.0 + part * 0.2 })
}

/// Ayara ve Windows'un temasına göre bu karenin renklerini seçer.
pub fn choose(ctx: &Context, settings: &Settings) -> Colors {
    ctx.set_theme(match settings.theme {
        Theme::Auto => ThemePreference::System,
        Theme::Dark => ThemePreference::Dark,
        Theme::Light => ThemePreference::Light,
    });
    let mut colors = if ctx.theme() == egui::Theme::Dark { DARK } else { LIGHT };
    let (_, dark, light) = ACCENTS[settings.accent.min(ACCENTS.len() - 1)];
    colors.accent = if colors.dark { dark } else { light };
    CURRENT.set(colors);
    colors
}

/// egui'nin kendi parçaları (menü, ipucu, yazı kutusu) da aynı renkleri kullansın.
pub fn install(ctx: &Context) {
    for (theme, colors) in [(egui::Theme::Dark, DARK), (egui::Theme::Light, LIGHT)] {
        ctx.style_mut_of(theme, |style| {
            let visuals = &mut style.visuals;
            visuals.panel_fill = colors.background;
            visuals.window_fill = colors.raised;
            visuals.window_stroke = egui::Stroke::new(1.0, colors.over(28));
            visuals.menu_corner_radius = egui::CornerRadius::same(8);
            visuals.override_text_color = Some(colors.text);
            visuals.selection.bg_fill = colors.over(60);
            visuals.selection.stroke.color = colors.text;
            style.interaction.selectable_labels = false;
            style.spacing.scroll = egui::style::ScrollStyle::floating();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Yazılar her iki temada da zeminden yeterince ayrılmalı (WCAG: en az 4,5).
    #[test]
    fn text_is_readable() {
        let light = |c: Color32| {
            let part = |v: u8| {
                let v = f32::from(v) / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * part(c.r()) + 0.7152 * part(c.g()) + 0.0722 * part(c.b())
        };
        let contrast = |a, b| {
            let (a, b) = (light(a), light(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        for colors in [DARK, LIGHT] {
            for ground in [colors.background, colors.bar, colors.raised] {
                for text in [colors.text, colors.muted, colors.error] {
                    assert!(contrast(text, ground) >= 4.5, "{text:?} / {ground:?}");
                }
            }
        }
        // Çubuk kapağın rengini alınca da. Işık koyuda en çok 70, açıkta en az 204 oluyor.
        for (colors, edge) in [(DARK, 70.0), (LIGHT, 204.0)] {
            assert_eq!(colors.lit_bar(colors.background.to_array().map(f32::from)[..3].try_into().unwrap()), colors.bar);
            let bar = colors.lit_bar([edge; 3]);
            let badge = bar.blend(colors.over(20));
            let quiet = badge.blend(colors.quiet());
            let menu = colors.lit(colors.raised, [edge; 3], 0.6);
            assert!(contrast(colors.muted, menu) >= 4.5 && contrast(colors.text, menu) >= 4.5);
            for (text, ground) in [(colors.muted, bar), (colors.error, bar), (quiet, badge)] {
                let found = contrast(text, ground);
                assert!(found >= 4.5, "{text:?} / {ground:?}: {found:.2}");
            }
            for (name, dark, bright) in ACCENTS {
                let found = contrast(if colors.dark { dark } else { bright }, bar);
                assert!(found >= 3.0, "{name} / {ground:?}: {found:.2}", ground = bar);
            }
        }
        for (name, dark, bright) in ACCENTS {
            let (a, b) = (contrast(dark, DARK.bar), contrast(bright, LIGHT.background));
            assert!(a >= 3.0 && b >= 3.0, "{name}: {a:.1} {b:.1}");
        }
    }
}
